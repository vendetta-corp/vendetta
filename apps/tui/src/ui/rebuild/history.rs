//! Rebuilding and sorting the chooser's history list and recency-ordered project rows.

use super::super::*;

impl App {
    #[cfg(test)]
    pub(in crate::ui) fn update_history(
        &mut self,
        entries: Vec<vendetta_protocol::history::Entry>,
    ) {
        self.refresh_history(entries, true);
    }

    /// The history anew, the selected agent kept; with `keep_order`, in the
    /// order the chooser shows, else in the listing's, where a selection on the
    /// top row stays on the top row.
    pub(in crate::ui) fn refresh_history(
        &mut self,
        mut entries: Vec<vendetta_protocol::history::Entry>,
        keep_order: bool,
    ) {
        if !keep_order && self.history_selected == 0 {
            self.history_keys.clear();
        }
        entries.retain(|entry| !self.deleted_history.contains(&entry.agent_key()));
        if keep_order {
            let order: HashMap<_, _> = self
                .history
                .iter()
                .enumerate()
                .map(|(index, entry)| (entry.agent_key(), index))
                .collect();
            // Preserve this chooser's row order while refreshing live data. Stable
            // sorting appends new agents in the order supplied by the latest scan.
            entries
                .sort_by_key(|entry| order.get(&entry.agent_key()).copied().unwrap_or(usize::MAX));
        }
        self.history = entries;
        self.rebuild();
        self.keep_visible();
    }

    pub(in crate::ui) fn history_label(
        &self,
        entry: &vendetta_protocol::history::Entry,
        compact: bool,
    ) -> String {
        let (place, name, tail) = self.history_parts(entry, compact);
        format!("{place}{name}{tail}")
    }

    /// A history row's label as its place, its name, and what follows it.
    pub(in crate::ui) fn history_parts(
        &self,
        entry: &vendetta_protocol::history::Entry,
        compact: bool,
    ) -> (String, String, String) {
        if let Some(pane) = self.panes.iter().find(|p| entry.matches_pane(p)) {
            let title = pane
                .agents
                .iter()
                .find(|a| a.pid == entry.pid)
                .map(|a| a.title.as_str())
                .filter(|title| !title.is_empty())
                .unwrap_or(if entry.title.is_empty() {
                    &pane.window_name
                } else {
                    &entry.title
                });
            let place = if compact {
                format!("{}:{} ", self.pane_project(pane), pane.window_index)
            } else {
                format!("{} / {}: ", self.pane_project(pane), pane.window_index)
            };
            (place, title.to_owned(), String::new())
        } else if let Some(found) = self.unplaced.iter().find(|found| {
            live_unplaced(entry)
                && found.pid == entry.pid
                && found.provider.as_str() == entry.provider
        }) {
            let title = if found.title.is_empty() {
                found.provider.as_str()
            } else {
                &found.title
            };
            let project = self.entry_project(entry);
            let place = if compact {
                format!("{project} ")
            } else {
                format!("{project} / ")
            };
            (place, title.to_owned(), String::new())
        } else {
            let (project, title) = if entry.project.is_empty() {
                let project = std::path::Path::new(&entry.cwd)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(&entry.pane);
                (project, &entry.session_id)
            } else {
                (self.entry_project(entry), &entry.tab)
            };
            let recorded = entry.title.clone();
            let title = if !recorded.is_empty() {
                recorded
            } else if !title.is_empty() {
                title.to_owned()
            } else {
                // Outside tmux there is no tab to name it by.
                crate::harnesses::name(&entry.provider)
            };
            // A narrow row keeps the name ahead of the marker that would push it off.
            if compact {
                (format!("{project} "), title.to_owned(), " (exited)".into())
            } else {
                (
                    format!("{project} (exited) / "),
                    title.to_owned(),
                    String::new(),
                )
            }
        }
    }

    /// The history's rows anew. The selected agent stays selected wherever its
    /// row went; with it gone, the row now in its place is.
    pub(in crate::ui) fn rebuild_history(&mut self) {
        let query = self.query.folded();
        self.history_rows = self
            .history
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                let activity = entry.activity();
                if !self.config.history.events.contains(&activity)
                    || (self.attention_only && !activity.attention())
                    || (self.hide_exited && entry.exited)
                {
                    return false;
                }
                if !self.agent_filter.matches_provider(&entry.provider) {
                    return false;
                }
                // Its session, which no longer names its project, still
                // finds it, as in the tree.
                let session = self
                    .panes
                    .iter()
                    .find(|pane| entry.matches_pane(pane))
                    .map_or(entry.project.as_str(), |pane| pane.session_name.as_str());
                let text = format!(
                    "{} {} {} {} {} {}",
                    self.history_label(entry, false),
                    session,
                    entry.pane,
                    entry.provider,
                    activity.label(),
                    entry.detail
                )
                .folded();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .map(|(i, _)| i)
            .collect();
        // Muted agents below the rest, each part in the history's order (owner, 2026-12-08).
        let muted: Vec<bool> = self
            .history_rows
            .iter()
            .map(|i| {
                self.teams
                    .muted
                    .contains(&self.conversation(&self.history[*i]))
            })
            .collect();
        self.history_rows = vendetta_kit::switcher::unmuted_first(&muted)
            .into_iter()
            .map(|at| self.history_rows[at])
            .collect();
        let unmuted = muted.iter().filter(|muted| !**muted).count();
        self.history_muted_from = (unmuted > 0 && unmuted < muted.len()).then_some(unmuted);
        let keys: Vec<_> = self
            .history_rows
            .iter()
            .map(|i| self.history[*i].agent_key())
            .collect();
        let at = self.history_selected;
        let moved = self
            .history_keys
            .get(at)
            .filter(|key| keys.get(at) != Some(key))
            .and_then(|key| keys.iter().position(|other| other == key));
        self.history_selected = crate::select::within(moved.unwrap_or(at), keys.len());
        self.history_keys = keys;
    }

    /// A project's rows in the projects view: its schedules, then its live
    /// agents, most recently active first, then its other tabs, then its
    /// exited conversations, most recently active first. Each row keeps the
    /// rows beneath it.
    pub(in crate::ui) fn by_recency(&self, rows: Vec<Row>, session: &str) -> Vec<Row> {
        let mut units: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            match units.last_mut() {
                Some(unit) if row.parent.as_deref() != Some(session) => unit.push(row),
                _ => units.push(vec![row]),
            }
        }
        units.sort_by_cached_key(|unit| {
            let row = &unit[0];
            if row.key.starts_with(crate::project_file_ui::FILE_ROW_PREFIX) {
                (-1, 0)
            } else if row.key.starts_with("cron:") || row.key.ends_with(PAST_SCHEDULES) {
                (0, 0)
            } else if let Some(archive) = row.archive {
                (3, -self.history[archive].updated_ms)
            } else if row.key.starts_with(super::ENDED_ROW) {
                // Older than what the history holds, in the apps' order.
                (4, 0)
            } else if let Some(latest) = row_agents(row, &self.panes, &self.unplaced)
                .map(|agent| agent.updated_ms)
                .max()
            {
                (1, -latest)
            } else {
                (2, 0)
            }
        });
        units.into_iter().flatten().collect()
    }
}
