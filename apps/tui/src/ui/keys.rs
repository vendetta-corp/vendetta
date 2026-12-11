//! What keys, pastes, and mouse events do in the tree, and the actions they start.

use super::*;
use vendetta_protocol::rpc::teams::{AssignAgents, KeepAgents, MuteAgents, ReleaseAgents};

/// What the loop does after an event.
pub(super) enum Flow {
    /// Keep going.
    Stay,
    /// Leave the chooser, showing the target if there is one.
    Exit(Option<TerminalRef>),
    /// Leave for the terminal's own chooser.
    Native,
}

/// What one event does in the tree: paste into search or a name, scroll or click,
/// or a key's action in the current mode; then the launch dialog, when Enter
/// on a sandbox project asked for it.
pub(super) fn event(
    app: &mut App,
    event: Event,
    terminals: &Terminals,
    launch_terminal: &Option<String>,
) -> Result<Flow> {
    let flow = handle(app, event, terminals, launch_terminal)?;
    if std::mem::take(&mut app.new_agent_wanted) {
        new_agent(app, launch_terminal, None)?;
    }
    Ok(flow)
}

fn handle(
    app: &mut App,
    event: Event,
    terminals: &Terminals,
    launch_terminal: &Option<String>,
) -> Result<Flow> {
    if let Event::Paste(text) = &event {
        if matches!(app.mode, Mode::Search) {
            app.query.push_str(&crate::dialog::pasted_line(text));
            app.rebuild();
        } else if let Mode::Switcher(switcher) = &mut app.mode {
            switcher.query.push_str(&crate::dialog::pasted_line(text));
            switcher.active = 0;
        } else if let Mode::Rename(name) | Mode::Name { input: name, .. } = &mut app.mode {
            name.push_str(&crate::dialog::pasted_line(text));
        }
        return Ok(Flow::Stay);
    }
    if let Event::Mouse(mouse) = event {
        if matches!(app.mode, Mode::Normal) {
            let over_preview = app
                .preview_area
                .contains(Position::new(mouse.column, mouse.row));
            // The preview's chat scrolls its own transcript.
            if over_preview
                && app.chat_panel_shown()
                && let Some(chats) = app.chats.as_mut()
            {
                chats.mouse(mouse);
                return Ok(Flow::Stay);
            }
            match mouse.kind {
                MouseEventKind::ScrollDown if over_preview => app.preview_scroll.shift(3, 0),
                MouseEventKind::ScrollUp if over_preview => app.preview_scroll.shift(-3, 0),
                MouseEventKind::ScrollLeft if over_preview => app.preview_scroll.shift(0, -5),
                MouseEventKind::ScrollRight if over_preview => app.preview_scroll.shift(0, 5),
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                    let position = Position::new(mouse.column, mouse.row);
                    if app.history_area.contains(position) {
                        app.focus = Focus::History;
                    } else if app.projects_area.contains(position) {
                        app.focus = Focus::Tree;
                        if let Some(project) = app.current_project() {
                            app.selected = project;
                        }
                    } else if app.tree_area.contains(position) {
                        app.focus = Focus::Tree;
                        if app.projects_view() && app.on_project() {
                            app.enter_agents();
                        }
                    } else {
                        return Ok(Flow::Stay);
                    }
                    app.move_by(if mouse.kind == MouseEventKind::ScrollDown {
                        3
                    } else {
                        -3
                    });
                }
                MouseEventKind::Down(event::MouseButton::Left)
                    if app
                        .history_area
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    app.focus = Focus::History;
                    if let Some(row) = app.history_row_at((mouse.row - app.history_area.y) as usize)
                    {
                        app.select_position(row);
                    }
                }
                MouseEventKind::Down(event::MouseButton::Left)
                    if app
                        .projects_area
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    app.focus = Focus::Tree;
                    let rows = app.project_rows();
                    let position = app.projects_offset + (mouse.row - app.projects_area.y) as usize;
                    if let Some(&row) = rows.get(position).or(rows.last()) {
                        app.selected = row;
                        app.keep_visible();
                    }
                }
                MouseEventKind::Down(event::MouseButton::Left)
                    if app
                        .tree_area
                        .contains(Position::new(mouse.column, mouse.row)) =>
                {
                    app.focus = Focus::Tree;
                    let rows = app.list_rows(if app.projects_view() {
                        Panel::Agents
                    } else {
                        Panel::Tree
                    });
                    let position = app.offset + (mouse.row - app.tree_area.y) as usize;
                    if let Some(&row) = rows.get(position).or(rows.last()) {
                        app.selected = row;
                        app.keep_visible();
                    }
                }
                _ => {}
            }
        }
        return Ok(Flow::Stay);
    }
    let Event::Key(key) = event else {
        return Ok(Flow::Stay);
    };
    if key.kind == KeyEventKind::Release {
        return Ok(Flow::Stay);
    }
    let action = app.config.keys.action(key);
    app.error.clear();
    app.notice.clear();
    app.warning.clear();
    if action == Some(Action::Abort) {
        return Ok(Flow::Exit(None));
    }
    if matches!(app.mode, Mode::Normal | Mode::Search) {
        let direction = match action {
            Some(Action::PreviousProject) => Some(-1),
            Some(Action::NextProject) => Some(1),
            _ => None,
        };
        if let Some(direction) = direction {
            // Printable search input remains text, including rebound letters.
            if !matches!(app.mode, Mode::Search)
                || !matches!(key.code, KeyCode::Char(_))
                || !crate::keys::plain(&key)
            {
                app.move_project(direction);
                return Ok(Flow::Stay);
            }
        }
    }
    match &mut app.mode {
        Mode::Switcher(switcher) => {
            let mut switcher = std::mem::take(switcher);
            let typed = matches!(key.code, KeyCode::Char(_)) && crate::keys::plain(&key);
            let count = app.switcher_shown(&switcher.query).len();
            match action {
                Some(Action::Cancel | Action::Switcher) => {
                    app.mode = Mode::Normal;
                    return Ok(Flow::Stay);
                }
                Some(Action::Confirm) => {
                    let goal = app
                        .switcher_shown(&switcher.query)
                        .into_iter()
                        .nth(switcher.active)
                        .map(|entry| entry.goal);
                    let Some(goal) = goal else {
                        app.mode = Mode::Switcher(switcher);
                        return Ok(Flow::Stay);
                    };
                    return Ok(match app.switch_to(&goal, terminals) {
                        Some(target) => Flow::Exit(Some(target)),
                        None if app.close => Flow::Exit(None),
                        None => Flow::Stay,
                    });
                }
                Some(Action::Backspace) => {
                    switcher.query.pop();
                    switcher.active = 0;
                }
                Some(Action::ClearInput) => {
                    switcher.query.clear();
                    switcher.active = 0;
                }
                Some(Action::Down) if !typed && count > 0 => {
                    switcher.active = (switcher.active + 1) % count;
                }
                Some(Action::Up) if !typed && count > 0 => {
                    switcher.active = (switcher.active + count - 1) % count;
                }
                Some(Action::PageDown) if count > 0 => {
                    switcher.active = (switcher.active + 8).min(count - 1);
                }
                Some(Action::PageUp) => switcher.active = switcher.active.saturating_sub(8),
                _ => {
                    if let (true, KeyCode::Char(c)) = (typed, key.code) {
                        switcher.query.push(c);
                        switcher.active = 0;
                    }
                }
            }
            app.mode = Mode::Switcher(switcher);
            return Ok(Flow::Stay);
        }
        Mode::Search => {
            match action {
                Some(Action::Switcher)
                    if !crate::keys::plain(&key) || !matches!(key.code, KeyCode::Char(_)) =>
                {
                    app.mode = Mode::Switcher(Default::default());
                    return Ok(Flow::Stay);
                }
                Some(Action::Cancel) => {
                    app.query.clear();
                    app.search_scope = None;
                    app.mode = Mode::Normal;
                }
                // The filter stays, and so does the selection, in its list.
                Some(Action::Confirm) => app.mode = Mode::Normal,
                Some(Action::Backspace) => {
                    app.query.pop();
                    // A scoped search finds its match again as it widens.
                    if app.search_scope.is_some() {
                        app.rebuild();
                        app.select_search_match();
                    }
                }
                Some(Action::ClearInput) => {
                    app.query.clear();
                    app.rebuild();
                }

                Some(Action::Down)
                    if !matches!(key.code, KeyCode::Char(_)) || !crate::keys::plain(&key) =>
                {
                    app.move_by(1)
                }
                Some(Action::Up)
                    if !matches!(key.code, KeyCode::Char(_)) || !crate::keys::plain(&key) =>
                {
                    app.move_by(-1)
                }
                _ => {
                    if let KeyCode::Char(c) = key.code
                        && crate::keys::plain(&key)
                    {
                        app.query.push(c);
                        app.rebuild();
                        app.select_search_match();
                    }
                }
            }
            app.rebuild();
            return Ok(Flow::Stay);
        }
        Mode::Help => {
            match action {
                Some(Action::Down) => app.scroll_help(true, 1),
                Some(Action::Up) => app.scroll_help(false, 1),
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::First) => app.help_scroll = 0,
                Some(Action::Last) => app.help_scroll = app.help_max_scroll,
                _ => {}
            }
            if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                app.mode = Mode::Normal;
            }
            return Ok(Flow::Stay);
        }
        Mode::Jump { input, hints } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::Backspace) => {
                    input.pop();
                }
                _ if matches!(key.code, KeyCode::Char(c) if c.is_ascii_alphanumeric())
                    && crate::keys::plain(&key) =>
                {
                    let KeyCode::Char(c) = key.code else {
                        unreachable!()
                    };
                    input.push(c);
                    if let Some(i) = hints.labels.iter().position(|label| label == input) {
                        if app.activate_hint(i)
                            && let Some(target) = app.open_selected(terminals)
                        {
                            return Ok(Flow::Exit(Some(target)));
                        }
                    } else if !hints
                        .labels
                        .iter()
                        .any(|label| label.starts_with(input.as_str()))
                    {
                        input.clear();
                    }
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::Rename(input) => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::Backspace) => {
                    input.pop();
                }
                Some(Action::ClearInput) => input.clear(),
                Some(Action::Confirm) if !input.trim().is_empty() => {
                    if let Some(row) = app.rows.get(app.selected)
                        && let Some(target) = row.rename_target(&app.panes)
                    {
                        // A terminal refuses a name in use; say so, keeping the name to edit.
                        let taken =
                            terminals
                                .sessions_of(&target.server)
                                .ok()
                                .and_then(|sessions| {
                                    sessions
                                        .into_iter()
                                        .find(|session| session.name == *input)
                                        .map(|session| session.id)
                                });
                        if row.kind == Kind::Session && taken.is_some_and(|id| id != target.target)
                        {
                            app.error = format!(
                                "A session named {input} already exists; choose another name."
                            );
                            return Ok(Flow::Stay);
                        }
                        let result = terminals.rename(row.kind.into(), &target, input);
                        if let Err(e) = result {
                            app.error = e.to_string();
                        }
                    }
                    app.mode = Mode::Normal;
                }
                _ => {
                    if let KeyCode::Char(c) = key.code
                        && crate::keys::plain(&key)
                    {
                        input.push(c);
                    }
                }
            }
            return Ok(Flow::Stay);
        }
        Mode::Name {
            key: conversation,
            input,
        } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::Backspace) => {
                    input.pop();
                }
                Some(Action::ClearInput) => input.clear(),
                Some(Action::Confirm) => {
                    // The worker keeps the name; listings bring it back as the title.
                    let named = crate::server::shared(terminals.socket()).and_then(|server| {
                        server.call(
                            "rename_agent",
                            serde_json::json!({"conversation_key": conversation, "name": input}),
                        )
                    });
                    match named {
                        Ok(_) => app.mode = Mode::Normal,
                        Err(error) => app.error = format!("{error:#}"),
                    }
                }
                _ => {
                    if let KeyCode::Char(c) = key.code
                        && crate::keys::plain(&key)
                    {
                        input.push(c);
                    }
                }
            }
            return Ok(Flow::Stay);
        }
        Mode::Kill {
            deletion,
            sandbox_plan,
        } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    // The worker rebuilds the plan from its own state and
                    // carries it out only if it is what was confirmed.
                    let deletion = deletion.clone();
                    match deletion_request(&deletion, sandbox_plan.as_ref()).and_then(
                        |(method, arguments)| {
                            crate::server::shared(terminals.socket())?.call(method, arguments)
                        },
                    ) {
                        Ok(_) => {
                            for (entry, _) in &deletion.entries {
                                app.remove_history(entry);
                            }
                            app.notice = deletion_done(&deletion);
                        }
                        Err(error) => app.error = format!("{error:#}"),
                    }
                    app.tags.clear();
                    app.mode = Mode::Normal;
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::Stop(targets) => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    let targets = std::mem::take(targets);
                    app.notice = format!(
                        "Stopping {} agent{}…",
                        targets.len(),
                        if targets.len() == 1 { "" } else { "s" }
                    );
                    app.stopping = Some(stop_agents(terminals, targets));
                    app.tags.clear();
                    app.mode = Mode::Normal;
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::Restart { target, force } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::Confirm) => {
                    let (target, force) = (target.clone(), *force);
                    app.notice = format!("Restarting {}…", target_name(&target));
                    app.restarting = Some(restart_agent(terminals, target, force));
                    app.mode = Mode::Normal;
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::FileInfo(folder) => {
            let folder = folder.clone();
            match action {
                Some(Action::Cancel | Action::Confirm | Action::Quit) => app.mode = Mode::Normal,
                Some(Action::Trust) => app.decide_file(&folder),
                Some(Action::Down) => app.scroll_help(true, 1),
                Some(Action::Up) => app.scroll_help(false, 1),
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::ProjectFile(_) => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    if let Mode::ProjectFile(confirm) = std::mem::take(&mut app.mode) {
                        // Sent once with the hash shown; never retried.
                        match crate::server::shared(terminals.socket())
                            .map_err(|error| format!("{error:#}"))
                            .and_then(|server| crate::project_file_ui::send(&server, &confirm))
                        {
                            Ok(notice) => app.notice = notice,
                            Err(error) => app.error = error,
                        }
                    }
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::Absorb { .. } | Mode::Release(_) | Mode::DeleteElsewhere(_) => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    // One call each; an unknown outcome is never retried.
                    match std::mem::take(&mut app.mode) {
                        Mode::Absorb { manager, members } => {
                            app.notice = format!("Making {} their manager…", manager.name);
                            app.team_change =
                                Some(assign_team(terminals.socket(), manager, members));
                        }
                        Mode::Release(agents) => {
                            app.notice = "Releasing…".into();
                            app.team_change = Some(release_team(terminals.socket(), agents));
                        }
                        Mode::DeleteElsewhere(agents) => {
                            app.notice = "Deleting…".into();
                            app.team_change = Some(delete_elsewhere(terminals.socket(), agents));
                        }
                        _ => {}
                    }
                    app.tags.clear();
                }
                _ => {}
            }
            return Ok(Flow::Stay);
        }
        Mode::Normal => {}
    }
    if app.focus == Focus::History
        && matches!(
            action,
            Some(
                Action::Collapse
                    | Action::Expand
                    | Action::ToggleBranch
                    | Action::ExpandAll
                    | Action::CollapseAll
                    | Action::Tag
                    | Action::TagAll
                    | Action::ClearTags
                    | Action::CloseTagged
                    | Action::Rename
            )
        )
    {
        return Ok(Flow::Stay);
    }
    // What a share does not allow says why, and sends nothing.
    if let Some(refusal) = action
        .filter(|action| *action != Action::Confirm)
        .and_then(|action| app.share_refusal(action))
    {
        app.error = refusal;
        return Ok(Flow::Stay);
    }
    match action {
        Some(Action::Schedule) => app.open_schedules(terminals.socket()),
        Some(Action::Tasks) => app.open_tasks(terminals.socket(), false),
        Some(Action::Calendar) => app.open_tasks(terminals.socket(), true),
        Some(Action::People) => {
            app.people_screen = Some(crate::people_ui::Screen::new(terminals.socket()))
        }
        Some(Action::Close) if app.focus == Focus::History || app.selected_entry().is_some() => {
            if let Some(entry) = app.selected_entry().cloned() {
                if !entry.exited {
                    app.error = "Select an exited history entry first.".into();
                } else if app.on_another_worker(entry.pid) {
                    app.delete_elsewhere_mode(vec![app.entry_agent(&entry)]);
                } else if app.sandbox(entry.pid).is_some() {
                    app.delete_sandbox_conversation(&entry, terminals.socket());
                } else {
                    match planned(&app.server, Vec::new(), &app.panes, vec![entry], Vec::new()) {
                        Ok(deletion) => {
                            app.help_scroll = 0;
                            app.mode = Mode::Kill {
                                deletion,
                                sandbox_plan: None,
                            };
                        }
                        Err(error) => app.error = error.to_string(),
                    }
                }
            }
        }
        Some(Action::PreviewChat) => app.toggle_chat_panel(),
        Some(Action::PreviewEnter) if app.chat_panel_shown() => app.enter_chat_panel(),
        Some(Action::PreviewUp | Action::PreviewDown | Action::PreviewFollow)
            if app.chat_panel_shown() =>
        {
            if let Some(chats) = app.chats.as_mut() {
                chats.scroll_panel(match action {
                    Some(Action::PreviewUp) => 3,
                    Some(Action::PreviewDown) => -3,
                    _ => 0,
                });
            }
        }
        Some(Action::PreviewEnter) => {
            if let Some(pane) = app.selected_pane().cloned() {
                match crate::preview::capture(terminals, &pane.location()).and_then(|preview| {
                    crate::terminal::pinned(&pane).map(|target| (target, preview))
                }) {
                    Ok((target, preview)) => {
                        app.interaction = Some(target);
                        app.preview = Some(preview);
                        app.preview_pane = Some(pane.location());
                        app.preview_scroll = Scroll::default();
                        app.preview_error.clear();
                        app.error.clear();
                    }
                    Err(error) => app.error = error.to_string(),
                }
            } else if app.selected_sandbox().is_some() {
                app.error = sandbox_typing(&app.config.keys);
            } else if app.worker_screen().is_some() {
                app.error = format!(
                    "Its screen here is read-only; {} shows its chat.",
                    app.config.keys.label(Action::PreviewChat)
                );
            } else {
                app.error = "Select a live pane to enter its terminal.".into();
            }
        }
        Some(Action::PreviewExit) => {}
        Some(Action::FocusHistory) => {
            if app.history_shown() {
                app.focus = if app.focus == Focus::Tree {
                    Focus::History
                } else {
                    Focus::Tree
                };
            }
        }
        Some(Action::PreviewUp) => app.preview_scroll.shift(-3, 0),
        Some(Action::PreviewDown) => app.preview_scroll.shift(3, 0),
        Some(Action::PreviewLeft) => app.preview_scroll.shift(0, -5),
        Some(Action::PreviewRight) => app.preview_scroll.shift(0, 5),
        Some(Action::PreviewFollow) => app.preview_scroll = Scroll::default(),
        Some(Action::Quit) => return Ok(Flow::Exit(None)),
        // From a project's agents back to the projects; there, every project.
        Some(Action::Cancel) => {
            if !app.leave_agents() {
                app.clear_filters();
            }
        }
        Some(Action::Down) => app.move_by(1),
        Some(Action::Up) => app.move_by(-1),
        Some(Action::PageDown) => app.move_by(app.active_position().1 as isize),
        Some(Action::PageUp) => app.move_by(-(app.active_position().1 as isize)),
        Some(Action::First) => {
            app.select_position(0);
        }
        Some(Action::Last) => {
            app.select_position(app.active_position().2.saturating_sub(1));
        }
        Some(Action::Collapse) => app.branch(false),
        Some(Action::Expand) => app.branch(true),
        Some(Action::ToggleBranch) => {
            // On a manager, its team folds and unfolds.
            if let Some(manager) = app.row_team(app.selected) {
                app.toggle_team(manager);
            } else if let Some(row) = app.rows.get(app.selected) {
                app.branch(!app.is_expanded(&row.key));
            }
        }
        Some(Action::ExpandAll) => app.all_branches(true),
        Some(Action::CollapseAll) => app.all_branches(false),
        Some(Action::Search) => app.begin_search(),
        Some(Action::Jump) => app.begin_jump(String::new()),
        Some(Action::Switcher) => app.mode = Mode::Switcher(Default::default()),
        Some(Action::Chats) => app.toggle_chats(),
        Some(Action::OpenChat) => app.open_agent_chat(),
        Some(Action::Help) => {
            app.help_scroll = 0;
            app.mode = Mode::Help;
        }
        Some(Action::Preview) => app.config.preview.enabled = !app.config.preview.enabled,
        Some(Action::CycleView) => {
            app.agent_filter = app.agent_filter.next();
            app.rebuild();
        }
        Some(Action::Attention) => {
            app.attention_only = !app.attention_only;
            app.rebuild();
        }
        Some(Action::Exited) => {
            app.hide_exited = !app.hide_exited;
            save_hide_exited(app.hide_exited);
            app.rebuild();
        }
        Some(Action::Sort) => {
            app.config.sort = match app.config.sort {
                Sort::Activity => Sort::Name,
                Sort::Name => Sort::Status,
                Sort::Status => Sort::Activity,
            };
            app.rebuild();
        }
        Some(Action::Reverse) => {
            app.reverse = !app.reverse;
            app.rebuild();
        }
        Some(Action::ClearTags) => app.tags.clear(),
        Some(Action::NewSession) => {
            match app.session_cwd().map(Ok).unwrap_or_else(|| {
                std::env::current_dir()
                    .map(|path| path.to_string_lossy().into_owned())
                    .map(|cwd| {
                        if crate::sandboxes_ui::host_cwd(&cwd).is_ok() {
                            cwd
                        } else {
                            std::env::var("HOME").unwrap_or_else(|_| "/".into())
                        }
                    })
            }) {
                Ok(cwd) => app.session_dialog = Some(crate::session_ui::Dialog::new(cwd)),
                Err(error) => app.error = error.to_string(),
            }
        }
        Some(Action::NewAgent) => new_agent(app, launch_terminal, None)?,
        Some(Action::Tag) => {
            if let Some(row) = app.rows.get(app.selected)
                && (row.pane.is_some() || row.hostless().is_some())
                && !app.tags.remove(&row.key)
            {
                app.tags.insert(row.key.clone());
            }
        }
        Some(Action::TagAll) => {
            let (offset, height, _, _) = app.active_position();
            for index in app
                .list_rows(app.list_panel())
                .into_iter()
                .skip(offset)
                .take(height)
            {
                let row = &app.rows[index];
                if row.pane.is_some() || row.hostless().is_some() {
                    app.tags.insert(row.key.clone());
                }
            }
        }
        Some(Action::Close) => app.kill_mode(false),
        Some(Action::CloseTagged) => app.kill_mode(true),
        Some(Action::Stop) => app.stop_mode(),
        Some(Action::Restart) => app.restart_mode(),
        Some(Action::Absorb) => app.absorb_mode(),
        Some(Action::Mute) => app.toggle_mark(Mark::Mute, terminals.socket(), true),
        Some(Action::Keep) => app.toggle_mark(Mark::Keep, terminals.socket(), true),
        Some(Action::Release) => app.release_mode(),
        Some(Action::TeamChoice) => app.team_choice_dialog(terminals),
        Some(Action::EditProject) => app.project_editor(),
        Some(Action::OtherPlace) => app.go_other_place(),
        Some(Action::Trust) if app.focus == Focus::Tree => app.project_file_mode(),
        Some(Action::Rename) => {
            if let Some(refusal) = app.named_in_file() {
                app.error = refusal;
            } else if let Some((key, input)) = app.name_subject() {
                app.mode = Mode::Name { key, input };
            } else if let Some((_, current)) = app.rename_subject() {
                app.mode = Mode::Rename(current);
            } else {
                app.error =
                    "Cannot rename a managed project or a shared window; select an exact pane."
                        .into();
            }
        }
        Some(Action::Native) => {
            return Ok(Flow::Native);
        }
        Some(Action::Settings) => app.open_settings(terminals),
        Some(Action::MarkRead) => app.mark_selected_read(),
        Some(Action::MarkAllRead) => app.mark_all_read(),
        Some(Action::NextWaiting) => app.step_waiting(true),
        Some(Action::PreviousWaiting) => app.step_waiting(false),
        Some(Action::Overview) => {
            app.overview = Some(crate::pages_ui::Screen::new(
                terminals.clone(),
                false,
                app.wake.clone(),
            ));
        }
        Some(Action::Confirm) if app.enter_opens_chat() => app.open_chat_panel(),
        Some(Action::Confirm) => {
            if let Some(target) = app.open_selected(terminals) {
                return Ok(Flow::Exit(Some(target)));
            }
        }
        None if crate::keys::plain(&key) => {
            if let KeyCode::Char(c) = key.code {
                let input = c.to_string();
                let hints = app.jump_hints();
                if let Some(index) = hints.labels.iter().position(|label| label == &input) {
                    if app.activate_hint(index)
                        && let Some(target) = app.open_selected(terminals)
                    {
                        return Ok(Flow::Exit(Some(target)));
                    }
                } else if hints.labels.iter().any(|label| label.starts_with(c)) {
                    app.begin_jump(input);
                }
            }
        }
        _ => {}
    }
    Ok(Flow::Stay)
}

/// The launch dialog: for the tagged agents' new manager, where the first
/// runs, else where the selection is.
/// The launch dialog; a page's `draft` starts its first message.
pub(super) fn new_agent(
    app: &mut App,
    launch_terminal: &Option<String>,
    draft: Option<String>,
) -> Result<()> {
    // Tagged agents get a new manager; it starts where the first one runs.
    let team = app.tagged_team_agents();
    let in_window = launch_terminal.is_none() && crate::launch_options::window();
    if !team.is_empty() && in_window {
        app.error = "A manager starts in its project's Agents tab, and this chooser starts agents in a new terminal window; open the chooser in tmux to start one.".into();
        return Ok(());
    }
    if let Some(refusal) = app.team_refusal(&team) {
        app.error = refusal;
        return Ok(());
    }
    let (project, cwd) = match team.first() {
        Some(first) => (first.project.clone(), first.cwd.clone()),
        // From Chats, or with no project chosen, a new chat: neither a
        // project nor a folder. A terminal window needs a folder.
        None => match app.launch_place() {
            Some((project, _)) if project == vendetta_protocol::CHATS && !in_window => {
                (String::new(), String::new())
            }
            Some(place) => place,
            None if in_window => (
                String::new(),
                std::env::current_dir()?.to_string_lossy().into_owned(),
            ),
            None => (String::new(), String::new()),
        },
    };
    let provider = crate::launch_options::default_provider();
    // A collaborator's agent in a shared project starts in its sharer's sandbox.
    if team.is_empty()
        && let Some((sandbox, _)) = app.selected_received()
        && let Some(shared) = &sandbox.shared
    {
        let mut dialog = crate::launch_ui::Dialog::new(String::new(), String::new(), Vec::new())
            .in_shared(crate::launch_ui::SharedProject {
                person: shared.person.clone(),
                project: sandbox.sharer_project.clone(),
                by: shared.by.clone(),
            });
        dialog.seed_provider(&provider);
        app.launch_dialog = Some(dialog);
        return Ok(());
    }
    let mut dialog =
        crate::launch_ui::Dialog::new(project, cwd, app.config.master.sessions.profiles.clone())
            .on_server(app.server.clone())
            .with_projects(app.teams.projects.clone())
            .with_sandboxes(app.teams.sandbox_projects.clone());
    // Started from a plain terminal, new agents open beside it.
    match &launch_terminal {
        Some(terminal) => dialog = dialog.in_terminal(terminal.clone()),
        None if in_window => dialog = dialog.in_window(),
        None => {}
    }
    // The selection's folder, in a worktree, gives way to the project's
    // main checkout, where the worker starts it; a manager starts where its
    // first member runs.
    if team.is_empty() {
        dialog = dialog.at_main_checkout();
    }
    if !team.is_empty() {
        dialog = dialog.managing(
            team.into_iter()
                .map(|agent| crate::launch_ui::Member {
                    name: if agent.project.is_empty() {
                        agent.name
                    } else {
                        format!("{} · {}", agent.name, agent.project)
                    },
                    key: agent.key,
                })
                .collect(),
        );
    }
    if let Some(draft) = draft {
        dialog = dialog.with_draft(draft);
    }
    dialog.seed_provider(&provider);
    app.launch_dialog = Some(dialog);
    Ok(())
}

impl App {
    pub(super) fn focus_master(&mut self) {
        // A dispatched mutation is not cancellable: keep its receiver and
        // no-retry UI until the worker returns, just like the dialogs' Cancel.
        if self.screens().any(|screen| screen.busy()) {
            return;
        }
        // This navigation action must never submit a dialog or reach a terminal.
        self.mode = Mode::Normal;
        self.interaction = None;
        self.session_dialog = None;
        self.launch_dialog = None;
        self.team_dialog = None;
        self.project_dialog = None;
        self.schedule_manager = None;
        self.tasks_screen = None;
        self.people_screen = None;
        self.overview = None;
        self.launched_target = None;
        self.query.clear();
        self.agent_filter = View::All;
        self.attention_only = false;
        self.rebuild();
        let agent = self
            .panes
            .iter()
            .position(|pane| !pane.dead && self.master_pane(pane));
        if let Some(index) = agent
            && self.reveal(index)
        {
            self.focus = Focus::Tree;
            self.error.clear();
        } else if let Some(index) = self
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.key == MASTER_GROUP)
        {
            self.expanded.insert(self.rows[index].key.clone(), true);
            self.rebuild();
            self.focus = Focus::Tree;
            self.selected = index;
            self.error = "The Master agent is not running.".into();
            self.keep_visible();
        } else if self.config.master.on() {
            self.error = "The Master agent is not running.".into();
        } else {
            self.error = "There is no Master: [master.start] is not set.".into();
        }
    }

    /// Searches the list the selection is in. In the projects view that is
    /// the projects, by name, or one project's agents; a search begun in the
    /// other list starts afresh.
    pub(super) fn begin_search(&mut self) {
        let scope = if self.projects_view() && self.focus == Focus::Tree {
            if self.on_project() {
                Some(SearchScope::Projects)
            } else {
                self.current_project()
                    .map(|project| SearchScope::Agents(self.rows[project].label.clone()))
            }
        } else {
            None
        };
        if scope != self.search_scope {
            self.query.clear();
            self.search_scope = scope;
            self.rebuild();
        }
        self.mode = Mode::Search;
    }

    /// Back from a project's agents to the project, which keeps the agent
    /// selected there for Right or Enter. False outside them.
    pub(super) fn leave_agents(&mut self) -> bool {
        if !self.projects_view() || self.focus != Focus::Tree || self.on_project() {
            return false;
        }
        let Some(project) = self.current_project() else {
            return false;
        };
        self.selected = project;
        self.keep_visible();
        true
    }

    /// The selected project's agents, at the row last selected there.
    pub(super) fn enter_agents(&mut self) {
        let rows = self.agent_rows();
        let remembered = self
            .current_project()
            .and_then(|project| self.agent_memory.get(&self.rows[project].key))
            .and_then(|key| rows.iter().find(|i| &self.rows[**i].key == key));
        if let Some(&index) = remembered.or(rows.first()) {
            self.selected = index;
            self.keep_visible();
        }
    }

    /// Select the focused list's `index`th row.
    pub(super) fn select_position(&mut self, index: usize) {
        if self.focus == Focus::History {
            self.history_selected = crate::select::within(index, self.history_rows.len());
        } else {
            let rows = self.list_rows(self.list_panel());
            if let Some(row) = rows.get(index).or(rows.last()) {
                self.selected = *row;
            }
        }
        self.keep_visible();
    }

    /// While typing a search, the first row whose own name matches every
    /// word, so Enter opens what was searched for, not the project around it.
    pub(super) fn select_search_match(&mut self) {
        let query = self.query.folded();
        let words: Vec<_> = query.split_whitespace().collect();
        if words.is_empty() || self.focus != Focus::Tree {
            return;
        }
        // A scoped search keeps the selection in its list.
        if let Some(scope) = &self.search_scope {
            let found = match scope {
                SearchScope::Projects => self.project_rows().first().copied(),
                SearchScope::Agents(project) => self
                    .project_rows()
                    .into_iter()
                    .find(|i| &self.rows[*i].label == project)
                    .and_then(|start| {
                        self.rows[start + 1..]
                            .iter()
                            .take_while(|row| row.kind != Kind::Session)
                            .position(|row| {
                                let label = row.label.folded();
                                words.iter().all(|word| label.contains(word))
                            })
                            .map(|offset| start + 1 + offset)
                    }),
            };
            if let Some(index) = found {
                self.selected = index;
                self.keep_visible();
            }
            return;
        }
        if let Some(index) = self.rows.iter().position(|row| {
            let label = row.label.folded();
            words.iter().all(|word| label.contains(word))
        }) {
            self.selected = index;
            self.keep_visible();
        }
    }

    /// The line of the History panel the Muted line takes, when it is in view:
    /// between the last unmuted row and the first muted one.
    pub(super) fn history_muted_line(&self) -> Option<usize> {
        self.history_muted_from
            .filter(|from| *from > self.history_offset)
            .map(|from| from - self.history_offset)
            .filter(|line| *line < self.history_height)
    }

    /// The History row at a line of the panel; none on the Muted line.
    pub(super) fn history_row_at(&self, line: usize) -> Option<usize> {
        match self.history_muted_line() {
            Some(muted) if line == muted => None,
            Some(muted) if line > muted => Some(self.history_offset + line - 1),
            _ => Some(self.history_offset + line),
        }
    }

    pub(super) fn keep_visible(&mut self) {
        let height = self.history_height.max(1);
        if self.history_selected < self.history_offset {
            self.history_offset = self.history_selected;
        }
        if self.history_selected >= self.history_offset + height {
            self.history_offset = self.history_selected.saturating_sub(height - 1);
        }
        // The Muted line takes a line, so the last row can need one more.
        let last = self.history_rows.len().saturating_sub(height);
        let extra = self.history_muted_from.is_some_and(|from| from > last);
        self.history_offset = self.history_offset.min(last + usize::from(extra));
        while self.history_selected > self.history_offset
            && self.history_selected - self.history_offset
                + usize::from(
                    self.history_muted_line()
                        .is_some_and(|line| self.history_selected >= self.history_offset + line),
                )
                >= height
        {
            self.history_offset += 1;
        }
        if !self.projects_view() {
            self.offset = scrolled(self.offset, self.height, self.rows.len(), self.selected);
            return;
        }
        let projects = self.project_rows();
        let project = self.current_project().unwrap_or_default();
        self.projects_offset = scrolled(
            self.projects_offset,
            self.projects_height,
            projects.len(),
            projects
                .iter()
                .position(|i| *i == project)
                .unwrap_or_default(),
        );
        let agents = self.agent_rows();
        match agents.iter().position(|i| *i == self.selected) {
            Some(position) => {
                self.offset = scrolled(self.offset, self.height, agents.len(), position);
                let key = self.rows[self.selected].key.clone();
                self.agent_memory
                    .insert(self.rows[project].key.clone(), key);
            }
            // Beside the projects, a project's agents show from the top.
            None => self.offset = 0,
        }
    }

    pub(super) fn move_by(&mut self, delta: isize) {
        let (_, _, _, selected) = self.active_position();
        self.select_position(selected.saturating_add_signed(delta));
    }

    pub(super) fn jump_hints(&self) -> JumpHints {
        if let Mode::Jump { hints, .. } = &self.mode {
            return hints.clone();
        }
        let (offset, height, len, selected) = self.active_position();
        let count = height.min(len.saturating_sub(offset));
        let origin = if self.config.relative_jumps {
            selected.saturating_sub(offset).min(count.saturating_sub(1))
        } else {
            0
        };
        JumpHints {
            offset,
            count,
            origin,
            labels: (0..count)
                .map(|i| self.config.keys.hint(i, count))
                .collect(),
        }
    }

    pub(super) fn begin_jump(&mut self, input: String) {
        let hints = self.jump_hints();
        self.mode = Mode::Jump { input, hints };
    }

    pub(super) fn activate_hint(&mut self, index: usize) -> bool {
        let Some(selected) = self.jump_hints().row(index) else {
            return false;
        };
        self.select_position(selected);
        self.mode = Mode::Normal;
        !self.config.confirm_jumps
    }

    pub(super) fn branch(&mut self, open: bool) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        // A project's agents are beside it, always open: right goes into
        // them, and left from the first level comes back.
        if self.projects_view() && row.kind == Kind::Session {
            if open {
                self.enter_agents();
            }
            return;
        }
        if open
            && row.kind != Kind::Pane
            && row.archive.is_none()
            && row.hostless().is_none()
            && !row.key.starts_with("cron:")
        {
            if self.is_expanded(&row.key) {
                self.move_by(1);
            } else {
                self.set_expanded(row.key, true);
                self.rebuild();
            }
        } else if !open {
            // Inside the folded group, collapsing folds the group itself.
            if let Some(group) = row.parent.as_ref().filter(|p| p.ends_with(PAST_SCHEDULES)) {
                self.expanded.insert(group.clone(), false);
                self.rebuild();
                if let Some(i) = self.rows.iter().position(|r| &r.key == group) {
                    self.selected = i;
                    self.keep_visible();
                }
                return;
            }
            if row.kind != Kind::Pane
                && row.archive.is_none()
                && row.hostless().is_none()
                && self.is_expanded(&row.key)
            {
                self.set_expanded(row.key, false);
                self.rebuild();
            } else if let Some(parent) = row.parent
                && let Some(i) = self.rows.iter().position(|r| r.key == parent)
            {
                self.selected = i;
                self.keep_visible();
            }
        }
    }

    /// Opens or folds the row `key`; a project file's is remembered.
    pub(super) fn set_expanded(&mut self, key: String, open: bool) {
        match key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX) {
            Some(folder) => {
                self.file_open.insert(folder.to_owned(), open);
                self.file_open_changed = true;
            }
            None => {
                self.expanded.insert(key, open);
            }
        }
    }

    pub(super) fn all_branches(&mut self, open: bool) {
        self.config.expand = if open {
            Expand::Panes
        } else {
            Expand::Sessions
        };
        self.expanded.clear();
        self.rebuild();
    }

    pub(super) fn move_project(&mut self, direction: isize) {
        if self.focus == Focus::History {
            let Some(current) = self.selected_history() else {
                return;
            };
            let project = |entry: &vendetta_protocol::history::Entry| {
                self.panes
                    .iter()
                    .find(|p| entry.matches_pane(p))
                    .map(|p| self.pane_project(p).to_owned())
                    .unwrap_or_else(|| self.entry_project(entry).to_owned())
            };
            let current = project(current);
            let len = self.history_rows.len();
            if let Some(index) = (1..len)
                .map(|step| {
                    crate::select::turn(self.history_selected, direction * step as isize, len)
                })
                .find(|i| project(&self.history[self.history_rows[*i]]) != current)
            {
                self.select_position(index);
            }
            return;
        }
        let Some(current) = self.rows.get(self.selected) else {
            return;
        };
        let mut session = current;
        while let Some(parent) = &session.parent {
            let Some(row) = self.rows.iter().find(|row| &row.key == parent) else {
                return;
            };
            session = row;
        }
        let projects: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.kind == Kind::Session)
            .map(|(i, _)| i)
            .collect();
        let Some(position) = projects
            .iter()
            .position(|i| self.rows[*i].key == session.key)
        else {
            return;
        };
        self.selected = projects[crate::select::turn(position, direction, projects.len())];
        self.keep_visible();
    }

    /// Expand a pane's project (and its tab when it holds several panes), then
    /// select the most specific row for that exact pane.
    pub(super) fn reveal(&mut self, index: usize) -> bool {
        let Some(pane) = self.panes.get(index) else {
            return false;
        };
        let project = self.pane_group(pane);
        let siblings = self
            .panes
            .iter()
            .filter(|other| {
                other.server == pane.server
                    && other.session == pane.session
                    && other.window == pane.window
            })
            .count();
        let window = format!("{project}\x1f{:?}/{}", pane.server, pane.window);
        let (session, id) = (pane.session.clone(), pane.id.clone());
        self.expanded.insert(project, true);
        if siblings > 1 {
            self.expanded.insert(window, true);
        }
        self.rebuild();
        let Some(row) = self.origin_row(&session, &id) else {
            return false;
        };
        self.selected = row;
        self.keep_visible();
        true
    }

    /// Asks to stop the tagged rows' agents, or else the selection's.
    pub(super) fn stop_mode(&mut self) {
        if self.stopping.is_some() {
            self.error = "Agents are still stopping.".into();
            return;
        }
        let mut targets = self.live_targets(!self.tags.is_empty());
        // One a Stop has not ended is force stopped, once the kit offers it;
        // until then it is left stopping.
        let now = chrono::Utc::now().timestamp_millis();
        let mut waiting = Vec::new();
        for target in &mut targets {
            target.stopping_ms = self
                .teams
                .live
                .get(&(target.provider.clone(), target.pid))
                .and_then(|key| self.teams.stopping.get(key))
                .copied();
            if let Some(at) = target.stopping_ms
                && vendetta_kit::stop::stop_control(Some(at), now)
                    .action
                    .is_none()
            {
                waiting.push(if target.title.is_empty() {
                    target.provider.clone()
                } else {
                    clean(&target.title)
                });
            }
        }
        targets.retain(|target| {
            target.stopping_ms.is_none_or(|at| {
                vendetta_kit::stop::stop_control(Some(at), now)
                    .action
                    .is_some()
            })
        });
        if targets.is_empty() {
            self.error = if waiting.is_empty() {
                "No running agent is selected.".into()
            } else {
                format!(
                    "Still stopping: {}. Force stop is offered {} s after the Stop.",
                    waiting.join(", "),
                    vendetta_kit::stop::FORCE_STOP_AFTER_MS / 1000
                )
            };
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Stop(targets);
    }

    /// The live agents an action on the tagged rows, or else the selection,
    /// reaches, each pinned by its process start.
    fn live_targets(&self, tagged: bool) -> Vec<StopTarget> {
        let mut targets: Vec<StopTarget> = Vec::new();
        let sandboxes = self.teams.sandboxes.clone();
        let mut add = |agent: &vendetta_protocol::agent::Agent, project: &str| {
            if targets.iter().any(|t| t.pid == agent.pid) {
                return;
            }
            let process_key = sandboxes
                .get(&agent.pid)
                .map(|sandbox| sandbox.process_key.clone());
            let start = match &process_key {
                Some(_) => String::new(),
                None => vendetta_ui_common::process::process_start(agent.pid),
            };
            if start.is_empty() && process_key.is_none() {
                return;
            }
            targets.push(StopTarget {
                provider: agent.provider.to_string(),
                pid: agent.pid,
                start,
                process_key,
                title: agent.title.clone(),
                project: project.to_owned(),
                state: agent.state,
                stopping_ms: None,
            });
        };
        if self.focus == Focus::History && !tagged {
            if let Some(entry) = self.selected_history().filter(|entry| !entry.exited) {
                let found = self
                    .panes
                    .iter()
                    .flat_map(|pane| pane.agents.iter())
                    .chain(self.unplaced.iter())
                    .find(|agent| agent.pid == entry.pid);
                if let Some(agent) = found {
                    add(agent, &entry.project);
                }
            }
        } else {
            for (index, row) in self.rows.iter().enumerate() {
                let chosen = if tagged {
                    self.tags.contains(&row.key)
                } else {
                    index == self.selected
                };
                if !chosen || row.archive.is_some() {
                    continue;
                }
                for &member in &row.members {
                    let pane = &self.panes[member];
                    for agent in &pane.agents {
                        add(agent, self.pane_project(pane));
                    }
                }
                for &index in &row.agents {
                    let agent = &self.unplaced[index];
                    add(agent, &self.unplaced_project(agent));
                }
            }
        }
        targets
    }

    /// Asks to restart the selected agent on the installed build of its harness.
    pub(super) fn restart_mode(&mut self) {
        if self.restarting.is_some() {
            self.error = "An agent is still restarting.".into();
            return;
        }
        let mut targets = self.live_targets(false);
        let Some(target) = targets.pop().filter(|_| targets.is_empty()) else {
            self.error = if targets.is_empty() {
                "No running agent is selected.".into()
            } else {
                "Select one agent to restart.".into()
            };
            return;
        };
        self.mode = Mode::Restart {
            target,
            force: false,
        };
    }

    /// The trust key: trusting the selected project's file, approving what it
    /// added (or the selected declared agent alone), or stopping trusting it,
    /// once confirmed.
    pub(super) fn project_file_mode(&mut self) {
        // What the dialog would list did not read back: decide nothing on it.
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let decided = if let Some((file, agent)) = self.placeholder(row) {
            let only = (agent.state == "awaiting_approval").then_some(("agent", agent.id.as_str()));
            if only.is_none() && file.state == "trusted" {
                Err(format!(
                    "{} is not waiting for approval; {} on its project decides about the file.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ))
            } else {
                crate::project_file_ui::decide(file, only, &self.icons)
            }
        } else {
            let file = self
                .current_project()
                .and_then(|project| self.row_file(&self.rows[project]));
            match file {
                Some(file) => crate::project_file_ui::decide(file, None, &self.icons),
                None => Err("This project has no vendetta.toml.".into()),
            }
        };
        match decided {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    /// Starts the selected declared agent when it is paused or failed.
    pub(super) fn start_declared(&mut self, socket: &std::path::Path) -> bool {
        let Some((file, agent)) = self
            .rows
            .get(self.selected)
            .and_then(|row| self.placeholder(row))
        else {
            return false;
        };
        if !crate::project_file_ui::startable(agent.state) {
            self.error = match agent.state {
                "awaiting_approval" => format!(
                    "{} waits for your approval: {} approves it.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ),
                "untrusted" => format!(
                    "Its project's vendetta.toml waits for your trust: {} trusts it.",
                    self.config.keys.label(Action::Trust)
                ),
                _ => format!(
                    "{} is starting; the worker keeps it running.",
                    agent.shown_name()
                ),
            };
            return true;
        }
        let (folder, id) = (file.folder.clone(), agent.id.clone());
        match crate::server::shared(socket)
            .map_err(|error| format!("{error:#}"))
            .and_then(|server| crate::project_file_ui::start(&server, &folder, &id))
        {
            Ok(notice) => self.notice = notice,
            Err(error) => self.error = error,
        }
        true
    }

    /// Asks to make the selected agent the manager of the tagged agents.
    pub(super) fn absorb_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let keys = &self.config.keys;
        let members = self.tagged_team_agents();
        if members.is_empty() {
            self.error = format!(
                "Tag the agents to manage with {}, then select their manager and press {}.",
                keys.label(Action::Tag),
                keys.label(Action::Absorb)
            );
            return;
        }
        let manager = match self.selected_team_agents().as_slice() {
            [manager] => manager.clone(),
            [] => {
                self.error = "Select the agent that should manage the tagged ones.".into();
                return;
            }
            _ => {
                self.error = "The selection shows several agents; select the one that should manage the tagged ones.".into();
                return;
            }
        };
        let refusal = if manager.master {
            Some("The Master leads every agent already; it does not manage a team.".into())
        } else if let Some(above) = members
            .iter()
            .find(|member| self.teams.under(&manager.key, &member.key))
        {
            Some(format!(
                "{} leads {}'s team, so it cannot join it; untag it.",
                above.name, manager.name
            ))
        } else if members.iter().any(|member| member.key == manager.key) {
            Some(format!(
                "{} is tagged; untag it, or select another agent to manage the tagged ones.",
                manager.name
            ))
        } else {
            self.team_refusal(&members)
        };
        if let Some(refusal) = refusal {
            self.error = refusal;
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Absorb { manager, members };
    }

    /// Opens the selected project header's editor, for its record.
    pub(super) fn project_editor(&mut self) {
        let record = self
            .rows
            .get(self.selected)
            .filter(|row| {
                self.focus == Focus::Tree && row.kind == Kind::Session && row.key != MASTER_GROUP
            })
            .and_then(|row| {
                self.teams
                    .projects
                    .iter()
                    .find(|listed| listed.record.name == row.label)
            });
        match record {
            Some(record) => {
                self.project_dialog = Some(crate::project_ui::Dialog::new(record.clone()));
            }
            None => {
                self.error = "Select a project's header to edit its name, colour, and default place; a session in no repository has none.".into();
            }
        }
    }

    /// Opens the selected manager's "Team model & effort".
    pub(super) fn team_choice_dialog(&mut self, terminals: &Terminals) {
        match self.team_choice_manager() {
            Ok(manager) => {
                self.team_dialog = Some(
                    crate::launch_ui::TeamDialog::new(manager.key, manager.name, manager.project)
                        .load(terminals),
                );
            }
            Err(error) => self.error = error,
        }
    }

    /// Scrolls the open help or confirmation `lines` down or up, within its text.
    pub(super) fn scroll_help(&mut self, down: bool, lines: u16) {
        self.help_scroll = if down {
            self.help_scroll
                .saturating_add(lines)
                .min(self.help_max_scroll)
        } else {
            self.help_scroll.saturating_sub(lines)
        };
    }

    pub(super) fn toggle_mark(&mut self, mark: Mark, socket: &std::path::Path, tagged: bool) {
        let words = mark.words();
        if self.marking(mark).is_some() {
            self.error = words.busy.into();
            return;
        }
        match self.mark_targets(mark, tagged) {
            Ok((keys, on)) => {
                self.notice = if on {
                    words.progress.0
                } else {
                    words.progress.1
                }
                .into();
                *self.marking(mark) = Some(mark_agents(socket, mark, keys, on));
            }
            Err(error) => self.error = error,
        }
    }

    pub(super) fn release_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let chosen = if self.tags.is_empty() {
            self.selected_team_agents()
        } else {
            self.tagged_team_agents()
        };
        let agents: Vec<_> = chosen
            .into_iter()
            .filter(|agent| agent.manager || !agent.managers.is_empty())
            .collect();
        if agents.is_empty() {
            self.error = if self.tags.is_empty() {
                "The selection is in no team."
            } else {
                "No tagged agent is in a team."
            }
            .into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Release(agents);
    }

    /// The trust key on a project file's info: the same decision as on its
    /// row, confirmed the same way.
    pub(super) fn decide_file(&mut self, folder: &str) {
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(file) = self.teams.files.iter().find(|file| file.folder == folder) else {
            self.error = "The worker no longer lists that project file.".into();
            self.mode = Mode::Normal;
            return;
        };
        match crate::project_file_ui::decide(file, None, &self.icons) {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    /// What deleting a row deletes. The Master's header stands for the
    /// Master's panes, and Chats for its chats' while the Master runs there:
    /// one never takes the other.
    fn deletion_scopes(&self, row: &Row) -> Vec<SelectionScope> {
        let pane_scope = |pane: &Pane| SelectionScope::Pane {
            server: pane.server.clone(),
            session: pane.session.clone(),
            pane: pane.id.clone(),
        };
        match row.kind {
            Kind::Session if row.key == MASTER_GROUP => row
                .members
                .iter()
                .map(|&i| pane_scope(&self.panes[i]))
                .collect(),
            Kind::Session
                if row.label == vendetta_protocol::CHATS
                    && self.panes.iter().any(|pane| self.master_pane(pane)) =>
            {
                self.panes
                    .iter()
                    .filter(|pane| {
                        pane.project() == vendetta_protocol::CHATS && !self.master_pane(pane)
                    })
                    .map(pane_scope)
                    .collect()
            }
            Kind::Session => vec![SelectionScope::Project(row.label.clone())],
            Kind::Window => row
                .pane
                .and_then(|index| self.panes.get(index))
                .map(|pane| SelectionScope::Window {
                    project: pane.project().to_owned(),
                    server: pane.server.clone(),
                    session: pane.session.clone(),
                    window: pane.window.clone(),
                })
                .into_iter()
                .collect(),
            Kind::Pane => row
                .pane
                .and_then(|index| self.panes.get(index))
                .map(pane_scope)
                .into_iter()
                .collect(),
        }
    }

    /// Takes a finished team change's outcome, if one came.
    pub(super) fn poll_team_change(&mut self) {
        let Some(changing) = &self.team_change else {
            return;
        };
        let outcome = match changing.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(
                "The team change's outcome is unknown; check the tree before trying again.".into(),
            ),
        };
        match outcome {
            Ok((notice, None)) => self.notice = notice,
            Ok((notice, Some(warning))) => self.warning = format!("{notice} {warning}"),
            Err(error) => self.error = error,
        }
        self.team_change = None;
    }

    /// Confirms deleting another worker's agents: that worker stops each, if
    /// idle, and deletes its conversation; its chats here go with it.
    pub(super) fn delete_elsewhere_mode(&mut self, agents: Vec<TeamAgent>) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        if agents.is_empty() {
            self.error = "That agent is no longer listed.".into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::DeleteElsewhere(agents);
    }

    pub(super) fn kill_mode(&mut self, tagged: bool) {
        if let Some(row) = self.rows.get(self.selected).filter(|_| !tagged)
            && self.row_elsewhere(row)
        {
            let agents = self.elsewhere_agents(row);
            return self.delete_elsewhere_mode(agents);
        }
        if tagged
            && self
                .rows
                .iter()
                .any(|row| self.tags.contains(&row.key) && self.row_elsewhere(row))
        {
            self.error = "Another worker's agents are deleted one at a time; untag them.".into();
            return;
        }
        if !tagged
            && let Some((file, agent)) = self
                .rows
                .get(self.selected)
                .and_then(|row| self.placeholder(row))
        {
            self.error = format!(
                "{} is not running; take it out of {}/vendetta.toml, or stop trusting the file, to stop it running.",
                agent.shown_name(),
                file.folder.trim_end_matches('/')
            );
            return;
        }
        let chosen: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                if tagged {
                    self.tags.contains(&r.key)
                } else {
                    *i == self.selected
                }
            })
            .map(|(_, r)| r)
            .collect();
        let scopes: Vec<_> = chosen
            .iter()
            .filter(|row| row.archive.is_none())
            .flat_map(|row| self.deletion_scopes(row))
            .collect();
        // Confirmation retains logical scopes, while mutations remain exact.
        let targets = self
            .panes
            .iter()
            .filter(|pane| scopes.iter().any(|scope| scope.contains(pane)))
            .map(|pane| (Kind::Pane, pane.location()))
            .collect::<Vec<_>>();
        // The worker's live entries, as it will check them before deleting.
        let mut entries =
            self.history
                .iter()
                .filter(|entry| {
                    !entry.exited
                        && self.panes.iter().any(|pane| {
                            Deletion::contains(&targets, pane) && entry.matches_pane(pane)
                        })
                })
                .cloned()
                .collect::<Vec<_>>();
        for row in &chosen {
            if let Some(entry) = row.archive.and_then(|index| self.history.get(index))
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        for entry in &self.history {
            let Some((session, index)) = self.archive_place(entry) else {
                continue;
            };
            let selected = chosen.iter().any(|row| match row.kind {
                Kind::Session => row.key == session,
                Kind::Window => row.pane.is_some_and(|pane| {
                    !entry.managed
                        && self.panes[pane].managed_project.is_none()
                        && self.pane_group(&self.panes[pane]) == session
                        && self.panes[pane].window_index == index
                }),
                Kind::Pane => false,
            });
            if selected
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        // The worker never closes the chooser's own terminal; say so before
        // asking, not after.
        if self
            .panes
            .iter()
            .any(|pane| Deletion::contains(&targets, pane) && chooser_ancestor(pane.pid))
        {
            self.error =
                "That includes the chooser's own terminal; close it from another one.".into();
            return;
        }
        if !targets.is_empty() || !entries.is_empty() {
            match planned(&self.server, targets, &self.panes, entries, scopes) {
                Ok(deletion) => {
                    if let Err(error) = deletion.validate_members(&self.panes) {
                        self.error = error.to_string();
                        return;
                    }
                    self.help_scroll = 0;
                    self.mode = Mode::Kill {
                        deletion,
                        sandbox_plan: None,
                    };
                }
                Err(error) => self.error = error.to_string(),
            }
        } else if chosen.iter().any(|row| {
            row.hostless()
                .is_some_and(|index| self.sandbox(self.unplaced[index].pid).is_some())
        }) {
            self.error = format!(
                "A sandbox's agents have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        } else if chosen.iter().any(|row| row.hostless().is_some()) {
            self.error = format!(
                "Agents outside tmux have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        }
    }
}

fn save_hide_exited(hide: bool) {
    remember("hide_exited", hide);
}

/// A list's scroll that keeps `selected` among its `height` shown rows.
fn scrolled(offset: usize, height: usize, len: usize, selected: usize) -> usize {
    let mut offset = offset.min(selected);
    if selected >= offset + height {
        offset = selected.saturating_sub(height.saturating_sub(1));
    }
    offset.min(len.saturating_sub(height))
}

/// Stops each agent through the core's guarded shutdown, the same one the app
/// and Telegram use: exact identity, no open question or approval, one SIGTERM,
/// and confirmed exit. Nothing is retried.
fn stop_agents(terminals: &Terminals, targets: Vec<StopTarget>) -> mpsc::Receiver<(bool, String)> {
    let (sender, receiver) = mpsc::channel();
    let socket = terminals.socket().to_path_buf();
    std::thread::spawn(move || {
        let result = (|| -> Result<(bool, String)> {
            let control = crate::server::shared(&socket)?;
            let listed = control.call("list_agents", serde_json::json!({}))?;
            // Record restorable metadata before any process exits.
            control.call("list_history", serde_json::json!({}))?;
            let (mut stopped, mut skipped, mut uncertain) = (0, Vec::new(), Vec::new());
            let (mut forced, mut still) = (0, Vec::new());
            for target in &targets {
                let name = if target.title.is_empty() {
                    target.provider.clone()
                } else {
                    clean(&target.title)
                };
                let Some(id) = listed_id(&listed, target) else {
                    skipped.push(name);
                    continue;
                };
                // One a Stop did not end: SIGKILL to that same process.
                if target.stopping_ms.is_some() {
                    match control.call("kill_agent", serde_json::json!({"id": id})) {
                        Ok(receipt) if receipt["killed"] == true => forced += 1,
                        Ok(_) => skipped.push(name),
                        Err(_) => uncertain.push(name),
                    }
                    continue;
                }
                match control.call(
                    "close_agent",
                    serde_json::json!({"id": id, "guard_state": true}),
                ) {
                    Ok(receipt) if receipt["terminated"] == true => stopped += 1,
                    Ok(receipt) if receipt["stopping"] == true => still.push(name),
                    Ok(_) => skipped.push(name),
                    Err(_) => uncertain.push(name),
                }
            }
            let mut message = if forced > 0 && stopped == 0 {
                format!(
                    "Force stopped {forced} agent{}; conversations stay in history.",
                    if forced == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "Stopped {} agent{}; conversations stay in history.",
                    stopped + forced,
                    if stopped + forced == 1 { "" } else { "s" }
                )
            };
            if !still.is_empty() {
                message.push_str(&format!(
                    " Still stopping: {}; force stop is offered {} s after the Stop.",
                    still.join(", "),
                    vendetta_kit::stop::FORCE_STOP_AFTER_MS / 1000
                ));
            }
            if !skipped.is_empty() {
                message.push_str(&format!(
                    " Left running (question, approval, or changed): {}.",
                    skipped.join(", ")
                ));
            }
            if !uncertain.is_empty() {
                message.push_str(&format!(
                    " Outcome unknown, check before retrying: {}.",
                    uncertain.join(", ")
                ));
            }
            Ok((
                skipped.is_empty() && uncertain.is_empty() && still.is_empty(),
                message,
            ))
        })();
        let _ =
            sender.send(result.unwrap_or_else(|error| (false, format!("Stop failed: {error:#}"))));
    });
    receiver
}

/// The worker's id for `target` in `list_agents`, while it is still the same
/// process.
fn listed_id(listed: &serde_json::Value, target: &StopTarget) -> Option<String> {
    let id = listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| match &target.process_key {
            // A sandbox agent, by its key; its sandbox's worker pins it.
            Some(key) => agent["process_key"] == key.as_str(),
            None => agent["pid"] == target.pid && agent["provider"] == target.provider.as_str(),
        })
        .and_then(|agent| agent["id"].as_str().map(str::to_owned));
    id.filter(|_| {
        target.process_key.is_some()
            || vendetta_ui_common::process::process_start(target.pid) == target.start
    })
}

/// Restarts one agent through the worker's `restart_agent`: its exact process
/// stops and its conversation resumes on the installed build. Never retried.
fn restart_agent(
    terminals: &Terminals,
    target: StopTarget,
    force: bool,
) -> mpsc::Receiver<Restarted> {
    let (sender, receiver) = mpsc::channel();
    let socket = terminals.socket().to_path_buf();
    std::thread::spawn(move || {
        let name = target_name(&target);
        let result = (|| -> Result<Restarted> {
            let control = crate::server::shared(&socket)?;
            let listed = control.call("list_agents", serde_json::json!({}))?;
            let Some(id) = listed_id(&listed, &target) else {
                return Ok(Restarted::Failed(format!("{name} is no longer running.")));
            };
            let reply =
                control.request(&vendetta_protocol::rpc::agents::RestartAgent { id, force })?;
            Ok(restart_outcome(&reply, target, force))
        })();
        let _ = sender.send(result.unwrap_or_else(|error| {
            Restarted::Failed(format!(
                "Restart of {name}: outcome unknown, check before retrying: {error:#}"
            ))
        }));
    });
    receiver
}

/// What `restart_agent`'s reply means for `target`: a busy refusal asks to
/// force it; another says why, without its code.
pub(super) fn restart_outcome(
    reply: &vendetta_protocol::rpc::agents::Restarted,
    target: StopTarget,
    force: bool,
) -> Restarted {
    let name = target_name(&target);
    if reply.restarted {
        let resending = reply.resending.unwrap_or(0);
        return Restarted::Done(match resending {
            0 => format!("Restarted {name} on the installed build."),
            1 => format!(
                "Restarted {name} on the installed build; it gets its pending message again."
            ),
            n => format!(
                "Restarted {name} on the installed build; it gets its {n} pending messages again."
            ),
        });
    }
    let reason = reply.reason.as_deref().unwrap_or_default();
    if !force && vendetta_kit::restart::offers_force(reason) {
        return Restarted::Busy(target);
    }
    let said = reason
        .split_once(": ")
        .map_or(reason, |(_, said)| said)
        .trim();
    Restarted::Failed(if said.is_empty() {
        format!("{name} was not restarted.")
    } else {
        format!("{name} was not restarted: {said}")
    })
}

/// Puts `members` in `manager`'s team through the worker, which tells the
/// manager. Never retried: a lost connection leaves the outcome unknown.
fn assign_team(
    socket: &std::path::Path,
    manager: TeamAgent,
    members: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let keys: Vec<String> = members.iter().map(|member| member.key.clone()).collect();
        crate::server::shared(&socket)
            .and_then(|server| {
                server.request(&AssignAgents {
                    manager: Some(manager.key.clone()),
                    members: keys,
                })
            })
            .map(|value| {
                let joined = value.members.len();
                let notice = match joined {
                    0 => format!("The tagged agents were already {}'s team.", manager.name),
                    1 => format!("{} now manages 1 more agent.", manager.name),
                    n => format!("{} now manages {n} more agents.", manager.name),
                };
                let warning = value
                    .notice_error
                    .filter(|_| !value.notified)
                    .map(|reason| format!("It was not told: {reason}."));
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            })
    })
}

fn mark_agents(
    socket: &std::path::Path,
    mark: Mark,
    keys: Vec<String>,
    on: bool,
) -> mpsc::Receiver<MarkOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        crate::server::shared(&socket)
            .and_then(|server| match mark {
                Mark::Mute => server
                    .request(&MuteAgents {
                        agents: keys,
                        muted: on,
                    })
                    .map(|value| (value.agents, value.muted)),
                Mark::Keep => server
                    .request(&KeepAgents {
                        agents: keys,
                        kept: on,
                    })
                    .map(|value| (value.agents, value.kept)),
            })
            .map_err(|error| format!("{}: {error:#}", mark.words().failed))
    })
}

/// Another worker's agents deleted there (`delete_agent`), one call each;
/// the first refusal ends it and says why.
fn delete_elsewhere(
    socket: &std::path::Path,
    agents: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let server = crate::server::shared(&socket).map_err(|error| format!("{error:#}"))?;
        for agent in &agents {
            let reply = server
                .call("delete_agent", serde_json::json!({"agent": agent.key}))
                .map_err(|error| {
                    format!(
                        "Deleting {} failed: {error:#}. Check the tree before trying again.",
                        agent.name
                    )
                })?;
            if reply["deleted"] != true {
                let reason = reply["reason"].as_str().unwrap_or("it was refused");
                return Err(format!("{} was not deleted: {reason}.", agent.name));
            }
        }
        let n = agents.len();
        Ok((
            format!(
                "Deleted {n} agent{} on its worker.",
                if n == 1 { "" } else { "s" }
            ),
            None,
        ))
    })
}

fn release_team(socket: &std::path::Path, agents: Vec<TeamAgent>) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let keys: Vec<String> = agents.iter().map(|agent| agent.key.clone()).collect();
        crate::server::shared(&socket)
            .and_then(|server| {
                server.request(&ReleaseAgents {
                    agents: keys,
                    manager: None,
                })
            })
            .map(|value| {
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let (released, dismissed) = (value.released.len(), value.dismissed.len());
                let mut parts = Vec::new();
                if dismissed > 0 {
                    parts.push(format!("Dissolved {dismissed} team{}", plural(dismissed)));
                }
                if released > 0 || dismissed == 0 {
                    parts.push(format!(
                        "{released} agent{} left every team",
                        plural(released)
                    ));
                }
                let notice = format!("{}.", parts.join("; "));
                let warning = value
                    .notice_error
                    .filter(|_| !value.notified)
                    .map(|reason| format!("A manager was not told: {reason}."));
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            })
    })
}
