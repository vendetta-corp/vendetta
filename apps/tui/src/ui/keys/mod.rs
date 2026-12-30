//! What keys, pastes, and mouse events do in the tree, and the actions they start.

mod actions;
mod modes;
mod navigation;
mod workers;

use super::*;
#[cfg(test)]
pub(super) use workers::{restart_outcome, restart_rpc_refusal};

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
    // The By state view takes only keys, and those a peek or confirm over it does not.
    if app.by_state.is_some() && !matches!(event, Event::Key(_)) {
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
    if matches!(app.mode, Mode::Normal | Mode::Search) && app.by_state.is_none() {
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
    if let Some(flow) = modes::handle_mode(app, key, action, terminals) {
        return Ok(flow);
    }
    if app.by_state.is_some() {
        return Ok(app.states_key(key, terminals).unwrap_or(Flow::Stay));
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
                                elsewhere: Vec::new(),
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
        Some(Action::OpenChat) => app.open_agent_chat(false),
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
                Sort::Steady => Sort::Activity,
                Sort::Activity => Sort::Name,
                Sort::Name => Sort::Status,
                Sort::Status => Sort::Steady,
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
        Some(Action::SwitchHeadless) => app.switch_headless_mode(),
        Some(Action::Absorb) => app.absorb_mode(),
        Some(Action::Mute) => app.toggle_mark(Mark::Mute, terminals.socket(), true),
        Some(Action::Pin) => app.toggle_pin(terminals.socket()),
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
        Some(Action::MarkRead) => app.mark_selected_read(),
        Some(Action::MarkAllRead) => app.mark_all_read(),
        Some(Action::ByState) => app.open_states(),
        Some(Action::Peek) => app.peek_selected(terminals.socket()),
        Some(Action::ApproveTagged) => app.approve_mode(terminals.socket()),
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

/// A new agent in a project another person shares, in its sharer's sandbox.
pub(super) fn new_shared_agent(
    app: &mut App,
    shared: crate::launch_ui::SharedProject,
    draft: Option<String>,
) {
    let mut dialog =
        crate::launch_ui::Dialog::new(String::new(), String::new(), Vec::new()).in_shared(shared);
    if let Some(draft) = draft {
        dialog = dialog.with_draft(draft);
    }
    dialog.seed_provider(&crate::launch_options::default_provider());
    app.launch_dialog = Some(dialog);
}

/// The launch dialog in the project a page names by its title.
pub(super) fn new_agent_in(
    app: &mut App,
    launch_terminal: &Option<String>,
    project: String,
    draft: Option<String>,
) -> Result<()> {
    let own = app.teams.has_project(&project);
    if !own && let Some(shared) = app.teams.shared_project(&project) {
        new_shared_agent(app, shared, draft);
        return Ok(());
    }
    if app.select_session(&project) {
        return new_agent(app, launch_terminal, draft);
    }
    if !own {
        app.error = app.teams.unlisted(&project, None);
        return Ok(());
    }
    // Listed, with no row in the tree as it is filtered.
    app.chat_place = Some((project, String::new()));
    let opened = new_agent(app, launch_terminal, draft);
    app.chat_place = None;
    opened
}

/// The launch dialog: for the tagged agents' new manager, where the first
/// runs, else where the selection is. A page's `draft` starts its first message.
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
        && app.chat_place.is_none()
        && let Some((sandbox, _)) = app.selected_received()
        && let Some(shared) = &sandbox.shared
    {
        let shared = crate::launch_ui::SharedProject {
            person: shared.person.clone(),
            project: sandbox.sharer_project.clone(),
            by: shared.by.clone(),
            gone: crate::launch_ui::ShareGone::of(shared.state),
        };
        new_shared_agent(app, shared, draft);
        return Ok(());
    }
    let mut dialog =
        crate::launch_ui::Dialog::new(project, cwd, app.config.master.sessions.profiles.clone())
            .on_server(app.server.clone())
            .with_projects(app.teams.projects.clone())
            .with_runs(
                crate::launch_ui::run_words(&app.teams.runs),
                app.teams.run_worker_names(),
            )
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

fn save_hide_exited(hide: bool) {
    remember("hide_exited", hide);
}
