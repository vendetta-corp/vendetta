//! Key handling for modal chooser overlays (switcher, search, help, jump, rename, confirmations).

use super::super::*;
use super::Flow;
use super::workers::{assign_team, delete_elsewhere, release_team, restart_agent, stop_agents};
use crossterm::event::KeyEvent;

pub(super) fn handle_mode(
    app: &mut App,
    key: KeyEvent,
    action: Option<Action>,
    terminals: &Terminals,
) -> Option<Flow> {
    match &mut app.mode {
        Mode::Switcher(switcher) => {
            let mut switcher = std::mem::take(switcher);
            let typed = matches!(key.code, KeyCode::Char(_)) && crate::keys::plain(&key);
            let count = app.switcher_shown(&switcher.query).len();
            match action {
                Some(Action::Cancel | Action::Switcher) => {
                    app.mode = Mode::Normal;
                    return Some(Flow::Stay);
                }
                Some(Action::Confirm) => {
                    let goal = app
                        .switcher_shown(&switcher.query)
                        .into_iter()
                        .nth(switcher.active)
                        .map(|entry| entry.goal);
                    let Some(goal) = goal else {
                        app.mode = Mode::Switcher(switcher);
                        return Some(Flow::Stay);
                    };
                    return Some(match app.switch_to(&goal, terminals) {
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
            Some(Flow::Stay)
        }
        Mode::Search => {
            match action {
                Some(Action::Switcher)
                    if !crate::keys::plain(&key) || !matches!(key.code, KeyCode::Char(_)) =>
                {
                    app.mode = Mode::Switcher(Default::default());
                    return Some(Flow::Stay);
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
            Some(Flow::Stay)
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
            Some(Flow::Stay)
        }
        Mode::Peek(_) => {
            app.peek_key(key, terminals.socket());
            Some(Flow::Stay)
        }
        Mode::Approve(_) => {
            app.approve_key(key, terminals.socket());
            Some(Flow::Stay)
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
                            return Some(Flow::Exit(Some(target)));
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
            Some(Flow::Stay)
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
                            return Some(Flow::Stay);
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
            Some(Flow::Stay)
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
            Some(Flow::Stay)
        }
        Mode::Kill {
            deletion,
            sandbox_plan,
            elsewhere,
        } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    // The worker rebuilds the plan from its own state and
                    // carries it out only if it is what was confirmed.
                    let deletion = deletion.clone();
                    let mut elsewhere = std::mem::take(elsewhere);
                    match deletion_request(&deletion, sandbox_plan.as_ref()) {
                        Ok(_) if app.deleting.is_some() => {
                            app.error = "Another deletion is still under way.".into();
                            elsewhere.clear();
                        }
                        Ok((method, arguments)) => {
                            let socket = terminals.socket().to_path_buf();
                            let reply = crate::background(move || {
                                let reply =
                                    crate::server::shared(&socket)?.call(method, arguments)?;
                                Ok(reply["continues"].as_str().map(str::to_owned))
                            });
                            app.deleting = Some((deletion, reply));
                            app.notice = "Deleting…".into();
                        }
                        Err(error) => {
                            app.error = format!("{error:#}");
                            elsewhere.clear();
                        }
                    }
                    app.tags.clear();
                    app.mode = Mode::Normal;
                    if !elsewhere.is_empty() {
                        app.delete_elsewhere_mode(elsewhere);
                    }
                }
                _ => {}
            }
            Some(Flow::Stay)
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
            Some(Flow::Stay)
        }
        Mode::Restart {
            target,
            force,
            headless,
        } => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::Confirm) => {
                    let (target, force, headless) = (target.clone(), *force, *headless);
                    app.notice = match headless {
                        Some(true) => format!("Moving {} headless…", target_name(&target)),
                        Some(false) => format!("Moving {} to a terminal…", target_name(&target)),
                        None => format!("Restarting {}…", target_name(&target)),
                    };
                    app.restarting = Some(restart_agent(terminals, target, force, headless));
                    app.mode = Mode::Normal;
                }
                _ => {}
            }
            Some(Flow::Stay)
        }
        Mode::FileInfo(place) => {
            let place = place.clone();
            match action {
                Some(Action::Cancel | Action::Confirm | Action::Quit) => app.mode = Mode::Normal,
                Some(Action::Trust) => app.decide_file(&place),
                Some(Action::Down) => app.scroll_help(true, 1),
                Some(Action::Up) => app.scroll_help(false, 1),
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                _ => {}
            }
            Some(Flow::Stay)
        }
        Mode::ProjectFile(_) => {
            match action {
                Some(Action::Cancel) => app.mode = Mode::Normal,
                Some(Action::PageDown) => app.scroll_help(true, 10),
                Some(Action::PageUp) => app.scroll_help(false, 10),
                Some(Action::Confirm) => {
                    if let Mode::ProjectFile(confirm) = std::mem::take(&mut app.mode) {
                        // Sent once with the hash shown; never retried.
                        app.notice = confirm.progress().into();
                        app.change_file(terminals.socket(), move |server| {
                            crate::project_file_ui::send(server, &confirm)
                        });
                    }
                }
                _ => {}
            }
            Some(Flow::Stay)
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
            Some(Flow::Stay)
        }
        Mode::Normal => None,
    }
}
