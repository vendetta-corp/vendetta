//! Tree, project, and history navigation, search scoping, jump hints, and scroll helpers.

use super::super::*;

impl App {
    pub(in crate::ui) fn focus_master(&mut self) {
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
    pub(in crate::ui) fn begin_search(&mut self) {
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
    pub(in crate::ui) fn leave_agents(&mut self) -> bool {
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
    pub(in crate::ui) fn enter_agents(&mut self) {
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
    pub(in crate::ui) fn select_position(&mut self, index: usize) {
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
    pub(in crate::ui) fn select_search_match(&mut self) {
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
    pub(in crate::ui) fn history_muted_line(&self) -> Option<usize> {
        self.history_muted_from
            .filter(|from| *from > self.history_offset)
            .map(|from| from - self.history_offset)
            .filter(|line| *line < self.history_height)
    }

    /// The History row at a line of the panel; none on the Muted line.
    pub(in crate::ui) fn history_row_at(&self, line: usize) -> Option<usize> {
        match self.history_muted_line() {
            Some(muted) if line == muted => None,
            Some(muted) if line > muted => Some(self.history_offset + line - 1),
            _ => Some(self.history_offset + line),
        }
    }

    pub(in crate::ui) fn keep_visible(&mut self) {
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

    pub(in crate::ui) fn move_by(&mut self, delta: isize) {
        let (_, _, _, selected) = self.active_position();
        self.select_position(selected.saturating_add_signed(delta));
    }

    pub(in crate::ui) fn jump_hints(&self) -> JumpHints {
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

    pub(in crate::ui) fn begin_jump(&mut self, input: String) {
        let hints = self.jump_hints();
        self.mode = Mode::Jump { input, hints };
    }

    pub(in crate::ui) fn activate_hint(&mut self, index: usize) -> bool {
        let Some(selected) = self.jump_hints().row(index) else {
            return false;
        };
        self.select_position(selected);
        self.mode = Mode::Normal;
        !self.config.confirm_jumps
    }

    pub(in crate::ui) fn branch(&mut self, open: bool) {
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
            && !row.key.starts_with(ENDED_ROW)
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
                && !row.key.starts_with(ENDED_ROW)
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
    pub(in crate::ui) fn set_expanded(&mut self, key: String, open: bool) {
        match key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX) {
            Some(place) => {
                self.file_open.insert(place.to_owned(), open);
                self.file_open_changed = true;
            }
            None => {
                self.expanded.insert(key, open);
            }
        }
    }

    pub(in crate::ui) fn all_branches(&mut self, open: bool) {
        self.config.expand = if open {
            Expand::Panes
        } else {
            Expand::Sessions
        };
        self.expanded.clear();
        self.rebuild();
    }

    pub(in crate::ui) fn move_project(&mut self, direction: isize) {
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
    pub(in crate::ui) fn reveal(&mut self, index: usize) -> bool {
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

    /// Expand an unplaced agent's project and select its row.
    pub(in crate::ui) fn reveal_unplaced(&mut self, index: usize) -> bool {
        let Some(agent) = self.unplaced.get(index) else {
            return false;
        };
        let project = self.unplaced_project(agent);
        self.expanded.insert(project, true);
        self.rebuild();
        let Some(row) = self
            .rows
            .iter()
            .position(|row| row.hostless() == Some(index))
        else {
            return false;
        };
        self.selected = row;
        self.keep_visible();
        true
    }

    /// Scrolls the open help or confirmation `lines` down or up, within its text.
    pub(in crate::ui) fn scroll_help(&mut self, down: bool, lines: u16) {
        self.help_scroll = if down {
            self.help_scroll
                .saturating_add(lines)
                .min(self.help_max_scroll)
        } else {
            self.help_scroll.saturating_sub(lines)
        };
    }
}

/// A list's scroll that keeps `selected` among its `height` shown rows.
fn scrolled(offset: usize, height: usize, len: usize, selected: usize) -> usize {
    let mut offset = offset.min(selected);
    if selected >= offset + height {
        offset = selected.saturating_sub(height.saturating_sub(1));
    }
    offset.min(len.saturating_sub(height))
}
