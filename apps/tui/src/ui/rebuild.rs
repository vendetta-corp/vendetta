//! Rebuilding the tree's rows and the history from what the worker lists.

use super::*;

impl App {
    #[cfg(test)]
    pub(super) fn update_history(&mut self, entries: Vec<vendetta_protocol::history::Entry>) {
        self.refresh_history(entries, true);
    }

    /// The history anew, the selected agent kept; with `keep_order`, in the
    /// order the chooser shows, else in the listing's, where a selection on the
    /// top row stays on the top row.
    pub(super) fn refresh_history(
        &mut self,
        mut entries: Vec<vendetta_protocol::history::Entry>,
        keep_order: bool,
    ) {
        let key = self
            .selected_history()
            .filter(|_| keep_order || self.history_selected > 0)
            .map(|e| e.agent_key());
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
        if let Some(index) = key.and_then(|key| {
            self.history_rows
                .iter()
                .position(|i| self.history[*i].agent_key() == key)
        }) {
            self.history_selected = index;
        }
        self.keep_visible();
    }

    pub(super) fn history_label(
        &self,
        entry: &vendetta_protocol::history::Entry,
        compact: bool,
    ) -> String {
        let (place, name, tail) = self.history_parts(entry, compact);
        format!("{place}{name}{tail}")
    }

    /// A history row's label as its place, its name, and what follows it.
    pub(super) fn history_parts(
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

    pub(super) fn rebuild_history(&mut self) {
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
                let text = format!(
                    "{} {} {} {} {}",
                    self.history_label(entry, false),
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
        self.history_selected = self
            .history_selected
            .min(self.history_rows.len().saturating_sub(1));
    }

    /// A project's rows in the projects view: its schedules, then its live
    /// agents, most recently active first, then its other tabs, then its
    /// exited conversations, most recently active first. Each row keeps the
    /// rows beneath it.
    pub(super) fn by_recency(&self, rows: Vec<Row>, session: &str) -> Vec<Row> {
        let mut units: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            match units.last_mut() {
                Some(unit) if row.parent.as_deref() != Some(session) => unit.push(row),
                _ => units.push(vec![row]),
            }
        }
        units.sort_by_cached_key(|unit| {
            let row = &unit[0];
            // A checkout ranks by the rows beneath it.
            if row.key.contains(CHECKOUT) {
                let latest = unit
                    .iter()
                    .flat_map(|row| row_agents(row, &self.panes, &self.unplaced))
                    .map(|agent| agent.updated_ms)
                    .max();
                return match latest {
                    Some(latest) => (1, -latest),
                    None => (
                        3,
                        -unit
                            .iter()
                            .filter_map(|row| row.archive)
                            .map(|archive| self.history[archive].updated_ms)
                            .max()
                            .unwrap_or(0),
                    ),
                };
            }
            if row.key.starts_with(crate::project_file_ui::FILE_ROW_PREFIX) {
                (-1, 0)
            } else if row.key.starts_with("cron:") || row.key.ends_with(PAST_SCHEDULES) {
                (0, 0)
            } else if let Some(archive) = row.archive {
                (3, -self.history[archive].updated_ms)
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

    pub(super) fn is_expanded(&self, key: &str) -> bool {
        self.expanded_as(key, self.agent_windows.contains(key))
    }

    /// Whether a row is unfolded; `agent_window` is a tab of several
    /// panes with an agent the chooser started, open by default with tabs.
    pub(super) fn expanded_as(&self, key: &str, agent_window: bool) -> bool {
        // Finished one-time schedules stay folded unless opened or searched.
        if key.ends_with(PAST_SCHEDULES) {
            return !self.query.is_empty() || self.expanded.get(key).copied().unwrap_or(false);
        }
        // A project file's row, by its folder: open while searching, as the
        // owner left it, or while the file needs them.
        if let Some(folder) = key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX) {
            return !self.query.is_empty()
                || self.file_open.get(folder).copied().unwrap_or_else(|| {
                    self.teams
                        .files
                        .iter()
                        .find(|file| file.folder == folder)
                        .is_some_and(|file| file.opens_by_default())
                });
        }
        // A project's checkouts are open unless folded.
        if key.contains(CHECKOUT) {
            return !self.query.is_empty() || self.expanded.get(key).copied().unwrap_or(true);
        }
        let session = !key.contains('\x1f');
        // The projects view lists a project's agents apart from it.
        if session && self.projects_view() {
            return true;
        }
        if !self.query.is_empty() && (session || self.query.contains('%')) {
            return true;
        }
        *self.expanded.get(key).unwrap_or(&match self.config.expand {
            Expand::Sessions => false,
            Expand::Tabs => session || agent_window,
            Expand::Panes => true,
        })
    }

    pub(super) fn rebuild(&mut self) {
        let old = self.rows.get(self.selected).map(|r| r.key.clone());
        self.agent_windows.clear();
        // The project each pane is listed under, by its record.
        let pane_projects: Vec<String> = self
            .panes
            .iter()
            .map(|pane| self.pane_project(pane).to_owned())
            .collect();
        // The checkout or worktree each pane, agent outside tmux, and history
        // entry is in, by place and path.
        let pane_checkouts: Vec<Option<(String, String)>> = self
            .panes
            .iter()
            .map(|pane| self.pane_checkout(pane).map(|c| (c.place, c.path)))
            .collect();
        let hostless_checkouts: Vec<Option<(String, String)>> = self
            .unplaced
            .iter()
            .map(|agent| {
                let (_, checkout) = self.teams.agent_record(agent)?;
                checkout.map(|c| (c.place, c.path))
            })
            .collect();
        let entry_checkouts: Vec<Option<(String, String)>> = self
            .history
            .iter()
            .map(|entry| {
                let (_, checkout) = self.teams.entry_record(entry)?;
                checkout.map(|c| (c.place, c.path))
            })
            .collect();
        let entry_projects: Vec<String> = self
            .history
            .iter()
            .map(|entry| self.entry_project(entry).to_owned())
            .collect();
        let mut project_keys: HashMap<&str, String> = self
            .panes
            .iter()
            .map(|pane| {
                (
                    pane.session_name.as_str(),
                    format!("{:?}/{}", pane.server, pane.session),
                )
            })
            .collect();
        for project in &pane_projects {
            project_keys
                .entry(project)
                .or_insert_with(|| format!("archive-{project}"));
        }
        let group_key = |project: &str| {
            project_keys
                .get(project)
                .cloned()
                .unwrap_or_else(|| format!("archive-{project}"))
        };
        // The Master's panes are listed under its own header, not their project's.
        let masters: Vec<bool> = self.panes.iter().map(|p| self.master_pane(p)).collect();
        let pane_key = |i: usize| {
            if masters[i] {
                MASTER_GROUP.to_owned()
            } else {
                project_keys[pane_projects[i].as_str()].clone()
            }
        };
        // Carry archive tree state into a restored native project session.
        let migrations: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Session && row.key != MASTER_GROUP)
            .filter_map(|row| {
                let next = group_key(&row.label);
                (next != row.key).then(|| (row.key.clone(), next))
            })
            .collect();
        let migrate = |key: String| {
            for (previous, next) in &migrations {
                if key == *previous {
                    return next.clone();
                }
                if let Some(suffix) = key
                    .strip_prefix(previous)
                    .filter(|suffix| suffix.starts_with('\x1f'))
                {
                    return format!("{next}{suffix}");
                }
            }
            key
        };
        let old = old.map(migrate);
        self.tags = self.tags.drain().map(&migrate).collect();
        self.expanded = self
            .expanded
            .drain()
            .map(|(key, value)| (migrate(key), value))
            .collect();
        let query = self.query.folded();
        let words: Vec<_> = query.split_whitespace().collect();
        let scope = self.search_scope.clone();
        // A row of `project` that `searchable` describes passes the search: in
        // the projects view, by its project's name, or only within one project.
        let passes = |project: &str, searchable: &str| match &scope {
            Some(SearchScope::Projects) => {
                let name = project.folded();
                words.iter().all(|word| name.contains(word))
            }
            Some(SearchScope::Agents(only)) if project != only => true,
            _ => words.iter().all(|word| searchable.contains(word)),
        };
        // Archives describe locations by name/index, never by live tmux IDs.
        // Check occupancy before applying filters: a hidden process still owns its tab.
        let mut archives: HashMap<String, Vec<(u32, usize)>> = HashMap::new();
        for (i, entry) in self.history.iter().enumerate() {
            let Some((session, index)) = self.archive_place(entry) else {
                continue;
            };
            if self.hide_exited
                || !self.agent_filter.matches_provider(&entry.provider)
                || (self.attention_only && !entry.activity().attention())
            {
                continue;
            }
            let searchable = format!(
                "{} {} {} {} {} {} {} {} {}",
                entry_projects[i],
                entry.project,
                entry.tab,
                entry.title,
                entry.provider,
                entry.cwd,
                entry.pane,
                entry.detail,
                entry.activity().label()
            )
            .folded();
            if !passes(&entry_projects[i], &searchable) {
                continue;
            }
            archives.entry(session).or_default().push((index, i));
        }
        let mut sessions: HashMap<String, Vec<usize>> = HashMap::new();
        let mut hidden_match = false;
        for (i, p) in self.panes.iter().enumerate() {
            if p.managed_project.is_none()
                && archives.get(&pane_key(i)).is_some_and(|entries| {
                    entries.iter().any(|(index, archive)| {
                        *index == p.window_index && !self.history[*archive].managed
                    })
                })
            {
                continue;
            }
            let searchable = format!(
                "{} {} {} {} {} {} {} {}",
                pane_projects[i],
                // Its session, which no longer names its project, still finds it.
                p.session_name,
                p.window_name,
                p.command,
                p.cwd,
                p.id,
                p.title,
                p.agents
                    .iter()
                    .map(|a| format!(
                        "{} {} {} {}",
                        a.provider,
                        a.state.label(),
                        a.detail,
                        a.title
                    ))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
            .folded();
            if !passes(&pane_projects[i], &searchable) {
                continue;
            }
            // A match the view or the needs-you filter hides, for the empty-list hint.
            if (self.agent_filter != View::All
                && !p
                    .agents
                    .iter()
                    .any(|a| self.agent_filter.matches_provider(a.provider.as_str())))
                || (self.attention_only
                    && !p
                        .agents
                        .iter()
                        .any(|a| matches!(a.state, State::Input | State::Approval)))
            {
                hidden_match = true;
                continue;
            }
            sessions.entry(pane_key(i)).or_default().push(i);
        }
        for session in archives.keys() {
            sessions.entry(session.clone()).or_default();
        }
        if let Some(project) = &self.origin_project
            && (words.is_empty() || matches!(scope, Some(SearchScope::Agents(_))))
            && pane_projects.iter().any(|name| name == project)
        {
            sessions.entry(group_key(project)).or_default();
        }
        // The project whose agents are searched stays, matching or not, and
        // keeps its place among the projects: it sorts by all its panes.
        let mut searched: Option<(String, Vec<usize>)> = None;
        if let Some(SearchScope::Agents(project)) = &scope
            && project_keys.contains_key(project.as_str())
        {
            let key = group_key(project);
            sessions.entry(key.clone()).or_default();
            let all = (0..self.panes.len())
                .filter(|i| pane_projects[*i] == *project)
                .collect();
            searched = Some((key, all));
        }
        let mut crons: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, record) in self.schedules.iter().enumerate() {
            let schedule = &record.schedule;
            let searchable = format!(
                "{} {} {} {} {} {}",
                crate::scheduling_ui::row_label(record),
                schedule.provider,
                schedule.cwd,
                schedule.tmux_session,
                schedule.session_id.as_deref().unwrap_or("new"),
                schedule.prompt
            )
            .folded();
            if !self.agent_filter.matches_provider(&schedule.provider)
                || (self.attention_only && !record.recovery_needed)
                || !passes(&schedule.tmux_session, &searchable)
            {
                continue;
            }
            let session = group_key(&schedule.tmux_session);
            sessions.entry(session.clone()).or_default();
            crons.entry(session).or_default().push(index);
        }
        // A project file that needs the owner, or declares agents not running
        // yet, shows its project.
        let mut file_projects: HashMap<String, String> = HashMap::new();
        for file in &self.teams.files {
            let searchable = format!("{} {}", file.project, file.folder).folded();
            if (file.icon().is_none() && self.placeholders(file).next().is_none())
                || (self.attention_only && file.icon().is_none())
                || !passes(&file.project, &searchable)
            {
                continue;
            }
            let session = group_key(&file.project);
            sessions.entry(session.clone()).or_default();
            file_projects.insert(session, file.project.clone());
        }
        // Every container project shows, agents or none, as the agents
        // filters and the needs-you filter allow an empty project to.
        let mut container_projects: HashMap<String, String> = HashMap::new();
        if self.agent_filter == View::All && !self.attention_only {
            for project in &self.teams.container_projects {
                if !passes(&project.name, &project.name.folded()) {
                    continue;
                }
                let session = group_key(&project.name);
                sessions.entry(session.clone()).or_default();
                container_projects.insert(session, project.name.clone());
            }
        }
        // Agents outside tmux join their git project, next to its tmux session.
        let hostless_projects: Vec<_> = self
            .unplaced
            .iter()
            .map(|found| self.unplaced_project(found))
            .collect();
        let mut hostless: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, found) in self.unplaced.iter().enumerate() {
            let agent = &found;
            let searchable = format!(
                "{} {} {} {} {} {}",
                hostless_projects[index],
                agent.provider,
                agent.state.label(),
                agent.detail,
                agent.title,
                agent.cwd
            )
            .folded();
            if !self.agent_filter.matches_provider(agent.provider.as_str())
                || (self.attention_only && !matches!(agent.state, State::Input | State::Approval))
                || !passes(&hostless_projects[index], &searchable)
            {
                continue;
            }
            let session = if self.is_master(agent) {
                MASTER_GROUP.to_owned()
            } else {
                group_key(&hostless_projects[index])
            };
            sessions.entry(session.clone()).or_default();
            hostless.entry(session).or_default().push(index);
        }
        let session_name = |session: &str, members: &[usize]| {
            if session == MASTER_GROUP {
                return MASTER_LABEL;
            }
            members
                .first()
                .map(|i| pane_projects[*i].as_str())
                .or_else(|| {
                    archives
                        .get(session)
                        .map(|entries| entry_projects[entries[0].1].as_str())
                })
                .or_else(|| {
                    crons
                        .get(session)
                        .map(|crons| self.schedules[crons[0]].schedule.tmux_session.as_str())
                })
                .or_else(|| {
                    hostless
                        .get(session)
                        .map(|agents| hostless_projects[agents[0]].as_str())
                })
                .or_else(|| {
                    pane_projects
                        .iter()
                        .map(String::as_str)
                        .find(|project| project_keys[project] == session)
                })
                .or_else(|| file_projects.get(session).map(String::as_str))
                .or_else(|| container_projects.get(session).map(String::as_str))
                .unwrap_or_default()
        };
        let mut sessions: Vec<_> = sessions.into_iter().collect();
        sessions.sort_by(|(sa, a), (sb, b)| {
            let whole = |session: &str, members: &'_ Vec<usize>| match &searched {
                Some((key, all)) if key == session => all.clone(),
                _ => members.clone(),
            };
            let (a, b) = (&whole(sa, a), &whole(sb, b));
            let name_a = session_name(sa, a);
            let name_b = session_name(sb, b);
            // The Master, then Chats, then the configured order.
            let first = |session: &str, name: &str| {
                if session == MASTER_GROUP {
                    0
                } else if name == vendetta_protocol::CHATS {
                    1
                } else {
                    2
                }
            };
            let pinned = first(sa, name_a).cmp(&first(sb, name_b));
            if !pinned.is_eq() {
                return pinned;
            }
            let order = match self.config.sort {
                Sort::Name => name_a.to_lowercase().cmp(&name_b.to_lowercase()),
                Sort::Activity => {
                    let activity = |members: &[usize]| {
                        members
                            .first()
                            .map(|i| self.panes[*i].activity)
                            .unwrap_or(0)
                    };
                    activity(b).cmp(&activity(a))
                }
                Sort::Status => {
                    let rank = |session: &str, members: &[usize]| {
                        members
                            .iter()
                            .flat_map(|i| self.panes[*i].agents.iter())
                            .chain(
                                hostless
                                    .get(session)
                                    .into_iter()
                                    .flatten()
                                    .map(|i| &self.unplaced[*i]),
                            )
                            .map(|a| a.state.priority())
                            .min()
                            .unwrap_or(5)
                    };
                    rank(sa, a).cmp(&rank(sb, b))
                }
            }
            .then_with(|| name_a.cmp(name_b));
            if self.reverse { order.reverse() } else { order }
        });
        let (mut nested, moved, moved_hostless) = self.teams_shown(&sessions, &hostless);
        // A folded team keeps its members out of their places, beneath a
        // manager that shows only how many there are and what they need.
        self.team_folds.clear();
        if !self.folded_teams.is_empty() {
            let folded: Vec<(Anchor, String)> = nested
                .keys()
                .filter_map(|anchor| {
                    let manager = self.anchor_manager(*anchor)?;
                    self.folded_teams
                        .contains(&manager)
                        .then_some((*anchor, manager))
                })
                .collect();
            for (anchor, manager) in folded {
                let mut seen = HashSet::new();
                let summary = self.team_summary(&nested, anchor, &mut seen);
                self.team_folds.insert(manager, summary);
                nested.remove(&anchor);
            }
        }
        let mut rows = Vec::new();
        for (session, mut members) in sessions {
            members.sort_by_key(|i| (self.panes[*i].window_index, self.panes[*i].index));
            let representative = members
                .iter()
                .find(|i| self.panes[**i].window_active && self.panes[**i].active)
                .or_else(|| members.first())
                .copied()
                .or_else(|| {
                    // Archives replace shell rows, not the live project target.
                    // Keep its active pane available even when no live members
                    // survive the archive/provider/search filters.
                    (0..self.panes.len())
                        .position(|i| {
                            let p = &self.panes[i];
                            pane_key(i) == session && p.window_active && p.active
                        })
                        .or_else(|| (0..self.panes.len()).position(|i| pane_key(i) == session))
                });
            rows.push(Row {
                key: session.clone(),
                parent: None,
                kind: Kind::Session,
                pane: representative,
                archive: None,
                label: session_name(&session, &members).to_owned(),
                members: members.clone(),
                agents: hostless.get(&session).cloned().unwrap_or_default(),
            });
            let first = rows.len();
            if !self.is_expanded(&session) {
                continue;
            }
            if let Some(indices) = crons.get(&session) {
                let now = chrono::Utc::now();
                let (past, current): (Vec<usize>, Vec<usize>) = indices
                    .iter()
                    .partition(|i| vendetta_schedule::finished(&self.schedules[**i], now));
                let schedule_row = |index: usize, parent: &str, kind: Kind| {
                    let record = &self.schedules[index];
                    Row {
                        key: format!("cron:{}", record.schedule.id),
                        parent: Some(parent.to_owned()),
                        kind,
                        pane: None,
                        archive: None,
                        members: vec![],
                        label: crate::scheduling_ui::row_label(record),
                        agents: vec![],
                    }
                };
                for index in current {
                    rows.push(schedule_row(index, &session, Kind::Window));
                }
                if !past.is_empty() {
                    let group = format!("{session}{PAST_SCHEDULES}");
                    rows.push(Row {
                        key: group.clone(),
                        parent: Some(session.clone()),
                        kind: Kind::Window,
                        pane: None,
                        archive: None,
                        members: vec![],
                        label: format!("Past schedules ({})", past.len()),
                        agents: vec![],
                    });
                    if self.is_expanded(&group) {
                        for index in past {
                            rows.push(schedule_row(index, &group, Kind::Pane));
                        }
                    }
                }
            }
            // A project in several checkouts lists each one's rows beneath
            // a row of its own; one in a single checkout, beneath itself.
            let mut checkouts: Vec<(String, String)> = members
                .iter()
                .filter_map(|i| pane_checkouts[*i].clone())
                .chain(
                    hostless
                        .get(&session)
                        .into_iter()
                        .flatten()
                        .filter(|index| !moved_hostless.contains(index))
                        .filter_map(|index| hostless_checkouts[*index].clone()),
                )
                .chain(
                    archives
                        .get(&session)
                        .into_iter()
                        .flatten()
                        .filter_map(|(_, archive)| entry_checkouts[*archive].clone()),
                )
                .collect();
            checkouts.sort();
            checkouts.dedup();
            let grouped = checkouts.len() > 1;
            let groups: Vec<Option<(String, String)>> = if grouped {
                std::iter::once(None)
                    .chain(checkouts.into_iter().map(Some))
                    .collect()
            } else {
                vec![None]
            };
            for group in groups {
                // Rows in no checkout stay beneath the project itself.
                let in_group =
                    |checkout: Option<&(String, String)>| !grouped || checkout == group.as_ref();
                let parent = match &group {
                    None => session.clone(),
                    Some((place, path)) => {
                        let key = format!("{session}{CHECKOUT}{place}:{path}");
                        rows.push(Row {
                            key: key.clone(),
                            parent: Some(session.clone()),
                            kind: Kind::Window,
                            pane: None,
                            archive: None,
                            members: vec![],
                            agents: vec![],
                            label: checkout_label(place, path),
                        });
                        if !self.is_expanded(&key) {
                            continue;
                        }
                        key
                    }
                };
                for &index in hostless.get(&session).into_iter().flatten() {
                    if moved_hostless.contains(&index)
                        || !in_group(hostless_checkouts[index].as_ref())
                    {
                        continue;
                    }
                    let agent = &self.unplaced[index];
                    let key = format!("hostless:{}:{}", agent.provider, agent.pid);
                    rows.push(Row {
                        key: key.clone(),
                        parent: Some(parent.clone()),
                        kind: Kind::Window,
                        pane: None,
                        archive: None,
                        members: vec![],
                        agents: vec![index],
                        label: if agent.title.is_empty() {
                            agent.provider.to_string()
                        } else {
                            agent.title.clone()
                        },
                    });
                    if let Some(team) = nested.get(&Anchor::Hostless(index)) {
                        rows.extend(self.member_rows(
                            team,
                            &key,
                            &hostless_projects[index],
                            &project_keys,
                            &hostless_projects,
                            &nested,
                            0,
                            false,
                        ));
                    }
                }
                let mut windows: std::collections::BTreeMap<(u32, String), Vec<usize>> =
                    std::collections::BTreeMap::new();
                for &i in members
                    .iter()
                    .filter(|i| in_group(pane_checkouts[**i].as_ref()))
                {
                    windows
                        .entry((
                            self.panes[i].window_index,
                            format!("{:?}/{}", self.panes[i].server, self.panes[i].window),
                        ))
                        .or_default()
                        .push(i);
                }
                let entries: Vec<(u32, usize)> = archives
                    .get(&session)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|(_, archive)| in_group(entry_checkouts[*archive].as_ref()))
                    .collect();
                for (index, _) in &entries {
                    windows.entry((*index, String::new())).or_default();
                }
                for ((index, window_id), window) in windows {
                    if window_id.is_empty() {
                        for (_, archive) in
                            entries.iter().filter(|(location, _)| *location == index)
                        {
                            let entry = &self.history[*archive];
                            rows.push(Row {
                                key: format!("archive:{:?}", entry.agent_key()),
                                parent: Some(parent.clone()),
                                kind: Kind::Window,
                                pane: None,
                                archive: Some(*archive),
                                members: vec![],
                                label: if entry.title.is_empty() {
                                    entry.tab.clone()
                                } else {
                                    format!("{index}: {}", entry.title.clone())
                                },
                                agents: vec![],
                            });
                        }
                    }
                    // Members listed beneath their manager leave their own tab.
                    let shown: Vec<usize> = window
                        .iter()
                        .copied()
                        .filter(|i| !moved.contains(i))
                        .collect();
                    let Some(representative) = shown
                        .iter()
                        .find(|i| self.panes[**i].active)
                        .or_else(|| shown.first())
                        .copied()
                    else {
                        continue;
                    };
                    let p = &self.panes[representative];
                    let key = format!("{}\x1f{:?}/{}", parent, p.server, p.window);
                    // A single native agent is already exactly targeted by its tab row.
                    if window.len() > 1
                        && window
                            .iter()
                            .any(|i| self.panes[*i].managed_project.is_some())
                    {
                        self.agent_windows.insert(key.clone());
                    }
                    // Listed children carry their own agent titles; the tab keeps its name.
                    let listed = window.len() > 1 && self.is_expanded(&key);
                    let title = if listed {
                        String::new()
                    } else {
                        titles(shown.iter().flat_map(|i| &self.panes[*i].agents))
                    };
                    rows.push(Row {
                        key: key.clone(),
                        parent: Some(parent.clone()),
                        kind: Kind::Window,
                        pane: Some(representative),
                        archive: None,
                        label: format!(
                            "{}: {}{}",
                            p.window_index,
                            if title.is_empty() {
                                &p.window_name
                            } else {
                                &title
                            },
                            if p.window_active {
                                format!(" {}", self.icons.get(Icon::Active))
                            } else {
                                String::new()
                            }
                        ),
                        members: shown.clone(),
                        agents: vec![],
                    });
                    if !self.is_expanded(&key) {
                        // Folded, the tab is the row of the one manager it shows.
                        for &i in &shown {
                            if let Some(team) = nested.get(&Anchor::Pane(i)) {
                                rows.extend(self.member_rows(
                                    team,
                                    &key,
                                    &pane_projects[i],
                                    &project_keys,
                                    &hostless_projects,
                                    &nested,
                                    0,
                                    false,
                                ));
                            }
                        }
                        continue;
                    }
                    for i in shown {
                        let p = &self.panes[i];
                        let title = titles(p.agents.iter());
                        let pane_key = format!("{key}.{}", p.id);
                        rows.push(Row {
                            key: pane_key.clone(),
                            parent: Some(key.clone()),
                            kind: Kind::Pane,
                            pane: Some(i),
                            archive: None,
                            // An agent pane is identified by its agent; other panes
                            // by their tmux index, ID and command.
                            label: if title.is_empty() {
                                format!(
                                    "{} {}{}  {}",
                                    p.index,
                                    p.id,
                                    if p.active {
                                        format!(" {}", self.icons.get(Icon::Active))
                                    } else {
                                        String::new()
                                    },
                                    p.command
                                )
                            } else if p.active {
                                format!("{title} {}", self.icons.get(Icon::Active))
                            } else {
                                title
                            },
                            members: vec![i],
                            agents: vec![],
                        });
                        if let Some(team) = nested.get(&Anchor::Pane(i)) {
                            rows.extend(self.member_rows(
                                team,
                                &pane_key,
                                &pane_projects[i],
                                &project_keys,
                                &hostless_projects,
                                &nested,
                                0,
                                false,
                            ));
                        }
                    }
                }
            }
            let label = rows[first - 1].label.clone();
            for file in self.teams.files.iter().filter(|file| file.project == label) {
                // The file's own row, first in its project, holding its
                // schedules and the declared agents not running at its top.
                let file_key = crate::project_file_ui::file_row_key(&file.folder);
                let searchable = format!(
                    "vendetta.toml {} {} {}",
                    file.project,
                    file.folder,
                    file.summary()
                )
                .folded();
                let listed = !(self.attention_only && file.icon().is_none())
                    && passes(&file.project, &searchable);
                let open = listed && self.is_expanded(&file_key);
                let mut schedules = Vec::new();
                let mut at = first;
                while at < rows.len() {
                    let declared = rows[at].parent.as_ref() == Some(&session)
                        && rows[at].key.strip_prefix("cron:").is_some_and(|id| {
                            self.schedules.iter().any(|record| {
                                record.schedule.id == id
                                    && record
                                        .schedule
                                        .source
                                        .as_ref()
                                        .is_some_and(|source| source.folder == file.folder)
                            })
                        });
                    if declared && listed {
                        schedules.push(rows.remove(at));
                    } else {
                        at += 1;
                    }
                }
                if listed {
                    rows.insert(
                        first,
                        Row {
                            key: file_key.clone(),
                            parent: Some(session.clone()),
                            kind: Kind::Window,
                            pane: None,
                            archive: None,
                            members: vec![],
                            agents: vec![],
                            label: "vendetta.toml".into(),
                        },
                    );
                }
                if open {
                    for (index, mut row) in schedules.into_iter().enumerate() {
                        row.parent = Some(file_key.clone());
                        row.kind = Kind::Pane;
                        rows.insert(first + 1 + index, row);
                    }
                }
                for agent in self.placeholders(file) {
                    let searchable = format!(
                        "{} {} {} {}",
                        agent.shown_name(),
                        agent.id,
                        agent.state,
                        agent.reason.as_deref().unwrap_or_default()
                    )
                    .folded();
                    let shown = if agent.provider.is_empty() {
                        self.agent_filter == View::All
                    } else {
                        self.agent_filter.matches_provider(&agent.provider)
                    };
                    if !shown
                        || (self.attention_only
                            && !matches!(agent.state, "failed" | "awaiting_approval"))
                        || !passes(&file.project, &searchable)
                    {
                        continue;
                    }
                    // Shown already: its conversation's own row.
                    if let Some(key) = &agent.conversation_key
                        && rows[first..]
                            .iter()
                            .any(|row| self.row_conversation(row).as_ref() == Some(key))
                    {
                        continue;
                    }
                    // Beneath its declared manager's row: one not running
                    // yet, else the manager's own conversation.
                    let manager = agent.manager.clone().and_then(|manager| {
                        let key = crate::project_file_ui::row_key(&file.folder, &manager);
                        let conversation = file
                            .agents
                            .iter()
                            .find(|other| other.id == manager)
                            .and_then(|other| other.conversation_key.clone());
                        rows[first..]
                            .iter()
                            .position(|row| row.key == key)
                            .or_else(|| {
                                let conversation = conversation?;
                                rows[first..].iter().position(|row| {
                                    self.row_conversation(row).as_ref() == Some(&conversation)
                                })
                            })
                            .map(|index| first + index)
                    });
                    let (parent, at, kind) = match manager {
                        Some(index) => {
                            // After the rows already beneath it.
                            let mut inside = HashSet::from([rows[index].key.clone()]);
                            let mut end = index + 1;
                            while let Some(row) = rows.get(end)
                                && row.parent.as_ref().is_some_and(|p| inside.contains(p))
                            {
                                inside.insert(row.key.clone());
                                end += 1;
                            }
                            (rows[index].key.clone(), end, Kind::Pane)
                        }
                        // At the top: beneath the file's row, while it is open.
                        None if listed => {
                            if !open {
                                continue;
                            }
                            let mut inside = HashSet::from([file_key.clone()]);
                            let mut end = first + 1;
                            while let Some(row) = rows.get(end)
                                && row.parent.as_ref().is_some_and(|p| inside.contains(p))
                            {
                                inside.insert(row.key.clone());
                                end += 1;
                            }
                            (file_key.clone(), end, Kind::Pane)
                        }
                        None => (session.clone(), rows.len(), Kind::Window),
                    };
                    rows.insert(
                        at,
                        Row {
                            key: crate::project_file_ui::row_key(&file.folder, &agent.id),
                            parent: Some(parent),
                            kind,
                            pane: None,
                            archive: None,
                            members: vec![],
                            agents: vec![],
                            label: agent.shown_name().to_owned(),
                        },
                    );
                }
            }
            if self.projects_view() {
                let project = rows.split_off(first);
                rows.extend(self.by_recency(project, &session));
            }
        }
        self.hidden_matches = hidden_match;
        self.rows = rows;
        self.rebuild_history();
        self.selected = old
            .and_then(|key| {
                self.rows.iter().position(|r| r.key == key).or_else(|| {
                    // A tab or pane that moved to another project, as its record
                    // is learned, is the same terminal: its key ends the same.
                    let (_, terminal) = key.rsplit_once('\x1f')?;
                    self.rows.iter().position(|r| {
                        r.key
                            .rsplit_once('\x1f')
                            .is_some_and(|(_, other)| other == terminal)
                    })
                })
            })
            .unwrap_or(self.selected.min(self.rows.len().saturating_sub(1)));
        // Searching a project's agents never leaves the project: with no match
        // left, its row is selected.
        if let Some(SearchScope::Agents(project)) = &self.search_scope
            && self
                .current_project()
                .is_none_or(|current| &self.rows[current].label != project)
            && let Some(row) = self
                .rows
                .iter()
                .position(|row| row.kind == Kind::Session && &row.label == project)
        {
            self.selected = row;
        }
        self.keep_visible();
    }

    /// The manager whose team this row heads, when it has one shown or folded.
    pub(super) fn row_team(&self, index: usize) -> Option<String> {
        let row = self.rows.get(index)?;
        let anchor = match (row.kind, row.pane, row.hostless()) {
            (Kind::Pane, Some(pane), _) => Anchor::Pane(pane),
            (_, _, Some(hostless)) => Anchor::Hostless(hostless),
            // A folded tab is the row of the one manager it shows.
            (Kind::Window, Some(pane), _) if !self.is_expanded(&row.key) => Anchor::Pane(pane),
            _ => return None,
        };
        let manager = self.anchor_manager(anchor)?;
        let heads = self.team_folds.contains_key(&manager)
            || self
                .rows
                .iter()
                .any(|other| other.parent.as_deref() == Some(row.key.as_str()));
        heads.then_some(manager)
    }

    /// The selection's other place, for a member whose project is none of
    /// its managers': from its own row, its oldest listed manager; from its
    /// row beneath a manager, its own. The conversation, and the footer's
    /// word for it.
    pub(super) fn other_place(&self) -> Option<(String, &'static str)> {
        let row = self.rows.get(self.selected)?;
        let key = self.row_conversation(row)?;
        if !self.elsewhere(&key, &self.conversation_project(&key)?) {
            return None;
        }
        if row.key.contains(BENEATH) {
            return Some((key, "its project"));
        }
        let manager = self
            .teams
            .managers_of(&key)
            .iter()
            .find(|manager| self.conversation_project(manager).is_some())?;
        Some((manager.clone(), "manager"))
    }

    /// Selects the selection's other place, unfolding its project and tab.
    pub(super) fn go_other_place(&mut self) {
        let Some((target, _)) = self.other_place() else {
            self.error =
                "Only a member in another project than its managers is listed in two places."
                    .into();
            return;
        };
        let Some(project) = self.conversation_project(&target) else {
            return;
        };
        self.focus = Focus::Tree;
        self.unfilter_to(&project);
        // Its most specific row, as `origin_row` picks one; its own before a copy.
        let find = |app: &Self| {
            app.rows
                .iter()
                .enumerate()
                .filter(|(_, row)| app.row_conversation(row).as_ref() == Some(&target))
                .max_by_key(|(index, row)| {
                    (
                        !row.key.contains(BENEATH),
                        match row.kind {
                            Kind::Session => 0,
                            Kind::Window => 1,
                            Kind::Pane => 2,
                        },
                        std::cmp::Reverse(*index),
                    )
                })
                .map(|(index, _)| index)
        };
        let mut found = find(self);
        // A folded tab of several agents names none: unfold it.
        if found.is_none()
            && let Some(pane) = self.panes.iter().find(|pane| {
                pane.agents
                    .iter()
                    .any(|agent| self.teams.key(agent) == Some(target.as_str()))
            })
        {
            let window = format!(
                "{}\x1f{:?}/{}",
                self.pane_group(pane),
                pane.server,
                pane.window
            );
            self.expanded.insert(window, true);
            self.rebuild();
            found = find(self);
        }
        // An exited manager with no row of its own: its history entry.
        let history = || {
            self.history_rows
                .iter()
                .position(|i| self.conversation(&self.history[*i]) == target)
        };
        match found {
            Some(row) => {
                self.selected = row;
                self.keep_visible();
            }
            None if let Some(position) = history() => {
                self.focus = Focus::History;
                self.history_selected = position;
                self.keep_visible();
            }
            None => {
                self.error = format!(
                    "{} is not in the list; Esc clears the search and filters.",
                    self.teams.name(&target)
                );
            }
        }
    }

    /// Folds or unfolds a manager's team, remembered for the next chooser.
    pub(super) fn toggle_team(&mut self, manager: String) {
        if !self.folded_teams.remove(&manager) {
            self.folded_teams.insert(manager);
        }
        let mut folded: Vec<&String> = self.folded_teams.iter().collect();
        folded.sort();
        remember_value(FOLDED_TEAMS, serde_json::json!(folded));
        self.rebuild();
    }

    /// The manager whose members show beneath this row.
    pub(super) fn anchor_manager(&self, anchor: Anchor) -> Option<String> {
        match anchor {
            Anchor::Pane(i) => self.panes.get(i)?.agents.iter().find_map(|agent| {
                self.teams
                    .key(agent)
                    .filter(|key| self.teams.managers.contains(*key))
                    .map(str::to_owned)
            }),
            Anchor::Hostless(i) => self
                .teams
                .key(self.unplaced.get(i)?)
                .filter(|key| self.teams.managers.contains(*key))
                .map(str::to_owned),
        }
    }

    /// How many are listed beneath `anchor`, at any depth, each once, and the
    /// most urgent of what they need from the owner: an approval, else a question.
    fn team_summary(
        &self,
        nested: &Nested,
        anchor: Anchor,
        seen: &mut HashSet<Anchor>,
    ) -> TeamFold {
        let mut fold = TeamFold::default();
        let Some((panes, hostless)) = nested.get(&anchor) else {
            return fold;
        };
        let members = panes
            .iter()
            .map(|(i, _)| Anchor::Pane(*i))
            .chain(hostless.iter().map(|(i, _)| Anchor::Hostless(*i)));
        for member in members {
            if !seen.insert(member) {
                continue;
            }
            fold.members += 1;
            let states: Vec<State> = match member {
                Anchor::Pane(i) => self.panes[i].agents.iter().map(|a| a.state).collect(),
                Anchor::Hostless(i) => vec![self.unplaced[i].state],
            };
            for state in states {
                fold.needs = match (fold.needs, state) {
                    (_, State::Approval) | (Some(State::Approval), _) => Some(State::Approval),
                    (_, State::Input) | (Some(State::Input), _) => Some(State::Input),
                    _ => None,
                };
            }
            let below = self.team_summary(nested, member, seen);
            fold.members += below.members;
            fold.needs = match (fold.needs, below.needs) {
                (Some(State::Approval), _) | (_, Some(State::Approval)) => Some(State::Approval),
                (Some(State::Input), _) | (_, Some(State::Input)) => Some(State::Input),
                _ => None,
            };
        }
        fold
    }

    /// Which members show beneath their manager, by its row, and so leave
    /// their own place. A manager's row is shown when its project is
    /// unfolded: its pane's row, or, folded, its tab's when every other
    /// agent there is its member; or its row outside tmux. Members show
    /// beneath it wherever they run, in the tree's order; the rest stay where
    /// they are. A member whose project is none of its managers' stays in
    /// its own place too, its rows beneath them copies.
    #[allow(clippy::type_complexity)]
    fn teams_shown(
        &self,
        sessions: &[(String, Vec<usize>)],
        hostless: &HashMap<String, Vec<usize>>,
    ) -> (Nested, HashSet<usize>, HashSet<usize>) {
        let mut nested: Nested = HashMap::new();
        let (mut moved, mut moved_hostless) = (HashSet::new(), HashSet::new());
        if self.teams.managed_by.is_empty() {
            return (nested, moved, moved_hostless);
        }
        let mut anchors: HashMap<String, Anchor> = HashMap::new();
        for (session, members) in sessions {
            if !self.is_expanded(session) {
                continue;
            }
            let mut windows: std::collections::BTreeMap<(String, String), Vec<usize>> =
                std::collections::BTreeMap::new();
            for &i in members {
                let pane = &self.panes[i];
                windows
                    .entry((pane.server.clone(), pane.window.clone()))
                    .or_default()
                    .push(i);
            }
            for ((server, window), panes) in windows {
                // As the tree lays the tab out, with every pane it holds.
                let key = format!("{session}\x1f{server:?}/{window}");
                let expanded = self.expanded_as(
                    &key,
                    panes.len() > 1
                        && panes
                            .iter()
                            .any(|i| self.panes[*i].managed_project.is_some()),
                );
                for &i in &panes {
                    for agent in &self.panes[i].agents {
                        let Some(manager) = self
                            .teams
                            .key(agent)
                            .filter(|key| self.teams.managers.contains(*key))
                        else {
                            continue;
                        };
                        let alone = panes.iter().filter(|other| **other != i).all(|other| {
                            self.panes[*other].agents.iter().all(|agent| {
                                self.teams
                                    .key(agent)
                                    .is_some_and(|key| self.teams.under(key, manager))
                            })
                        });
                        if expanded || alone {
                            anchors.entry(manager.to_owned()).or_insert(Anchor::Pane(i));
                        }
                    }
                }
            }
            for &index in hostless.get(session).into_iter().flatten() {
                if let Some(manager) = self
                    .teams
                    .key(&self.unplaced[index])
                    .filter(|key| self.teams.managers.contains(*key))
                {
                    anchors
                        .entry(manager.to_owned())
                        .or_insert(Anchor::Hostless(index));
                }
            }
        }
        if anchors.is_empty() {
            return (nested, moved, moved_hostless);
        }
        // A manager listed beneath its own manager is the row its members
        // go beneath, at any depth.
        loop {
            let mut added = false;
            let mut anchor = |key: Option<&str>, managers: &[String], at: Anchor| {
                if let Some(key) = key
                    && self.teams.managers.contains(key)
                    && !anchors.contains_key(key)
                    && managers.iter().any(|manager| anchors.contains_key(manager))
                {
                    anchors.insert(key.to_owned(), at);
                    added = true;
                }
            };
            for (session, members) in sessions {
                for &i in members {
                    for agent in &self.panes[i].agents {
                        anchor(
                            self.teams.key(agent),
                            self.teams.agent_managers(agent),
                            Anchor::Pane(i),
                        );
                    }
                }
                for &index in hostless.get(session).into_iter().flatten() {
                    let agent = &self.unplaced[index];
                    anchor(
                        self.teams.key(agent),
                        self.teams.agent_managers(agent),
                        Anchor::Hostless(index),
                    );
                }
            }
            if !added {
                break;
            }
        }
        // Beneath each of its managers' rows, oldest first; the first holds
        // its own row, the rest copies.
        let placed = |managers: &[String], own: Anchor| -> Vec<Anchor> {
            let mut list: Vec<Anchor> = Vec::new();
            for manager in managers {
                if let Some(&anchor) = anchors.get(manager)
                    && anchor != own
                    && !list.contains(&anchor)
                {
                    list.push(anchor);
                }
            }
            list
        };
        let mut seen = HashSet::new();
        for (session, members) in sessions {
            let mut members = members.clone();
            members.sort_by_key(|i| (self.panes[*i].window_index, self.panes[*i].index));
            for i in members {
                let pane = &self.panes[i];
                let Some(managers) = pane
                    .agents
                    .iter()
                    .map(|agent| self.teams.agent_managers(agent))
                    .find(|managers| managers.iter().any(|m| anchors.contains_key(m)))
                else {
                    continue;
                };
                let list = placed(managers, Anchor::Pane(i));
                if list.is_empty() {
                    continue;
                }
                let elsewhere = pane.agents.iter().any(|agent| {
                    self.teams
                        .key(agent)
                        .is_some_and(|key| self.elsewhere(key, self.pane_project(pane)))
                });
                if !elsewhere {
                    moved.insert(i);
                }
                // A linked tab shows its panes in each session; list them once.
                if seen.insert((pane.server.clone(), pane.id.clone())) {
                    for (n, anchor) in list.into_iter().enumerate() {
                        nested
                            .entry(anchor)
                            .or_default()
                            .0
                            .push((i, n > 0 || elsewhere));
                    }
                }
            }
            for &index in hostless.get(session).into_iter().flatten() {
                let managers = self.teams.agent_managers(&self.unplaced[index]);
                let list = placed(managers, Anchor::Hostless(index));
                if list.is_empty() {
                    continue;
                }
                let agent = &self.unplaced[index];
                let elsewhere = self
                    .teams
                    .key(agent)
                    .is_some_and(|key| self.elsewhere(key, &self.unplaced_project(agent)));
                if !elsewhere {
                    moved_hostless.insert(index);
                }
                for (n, anchor) in list.into_iter().enumerate() {
                    nested
                        .entry(anchor)
                        .or_default()
                        .1
                        .push((index, n > 0 || elsewhere));
                }
            }
        }
        (nested, moved, moved_hostless)
    }

    /// Whether the member `key` of `project` has managers, none of them in
    /// `project`: a manager no longer listed anywhere counts as elsewhere.
    pub(super) fn elsewhere(&self, key: &str, project: &str) -> bool {
        let managers = self.teams.managers_of(key);
        !managers.is_empty()
            && managers
                .iter()
                .all(|manager| self.conversation_project(manager).as_deref() != Some(project))
    }

    /// The project of a listed conversation: its live agent's, else its
    /// latest history entry's.
    pub(super) fn conversation_project(&self, key: &str) -> Option<String> {
        for pane in &self.panes {
            if pane
                .agents
                .iter()
                .any(|agent| self.teams.key(agent) == Some(key))
            {
                return Some(self.pane_project(pane).to_owned());
            }
        }
        if let Some(agent) = self
            .unplaced
            .iter()
            .find(|agent| self.teams.key(agent) == Some(key))
        {
            return Some(self.unplaced_project(agent));
        }
        self.history
            .iter()
            .find(|entry| self.conversation(entry) == key)
            .map(|entry| entry.project.clone())
    }

    /// The rows of a manager's members beneath its row `parent`, each
    /// targeting its own pane, named with its project when not `project`, the
    /// one they are listed in; a member that manages has its own beneath it.
    #[allow(clippy::too_many_arguments)]
    fn member_rows(
        &self,
        (panes, hostless): &Members,
        parent: &str,
        project: &str,
        project_keys: &HashMap<&str, String>,
        hostless_projects: &[String],
        nested: &Nested,
        depth: usize,
        copies: bool,
    ) -> Vec<Row> {
        // Deeper than any team the worker keeps loops; it stops here.
        const DEEPEST: usize = 32;
        let beneath = |anchor: Anchor, key: &str, copy: bool, rows: &mut Vec<Row>| {
            if depth < DEEPEST
                && let Some(team) = nested.get(&anchor)
            {
                rows.extend(self.member_rows(
                    team,
                    key,
                    project,
                    project_keys,
                    hostless_projects,
                    nested,
                    depth + 1,
                    copy,
                ));
            }
        };
        let named = |own: &str, title: String| {
            if own == project {
                title
            } else {
                format!("{own} / {title}")
            }
        };
        let mut rows = Vec::new();
        // A copy beneath another manager has a key of its own, as has
        // everyone beneath a copy.
        let copied = |key: String, copy: bool| {
            if copy {
                format!("{key}{BENEATH}{parent}")
            } else {
                key
            }
        };
        for &(i, copy) in panes {
            let copy = copy || copies;
            let p = &self.panes[i];
            let mut title = titles(p.agents.iter());
            if title.is_empty() {
                title = p.agents.first().map_or_else(
                    || p.window_name.clone(),
                    |agent| crate::harnesses::name(agent.provider.as_str()),
                );
            }
            // Its own pane row's key, so selection and tags follow it.
            let key = copied(
                format!(
                    "{}\x1f{:?}/{}.{}",
                    project_keys[self.pane_project(p)],
                    p.server,
                    p.window,
                    p.id
                ),
                copy,
            );
            rows.push(Row {
                key: key.clone(),
                parent: Some(parent.to_owned()),
                kind: Kind::Pane,
                pane: Some(i),
                archive: None,
                members: vec![i],
                agents: vec![],
                label: named(self.pane_project(p), title),
            });
            beneath(Anchor::Pane(i), &key, copy, &mut rows);
        }
        for &(index, copy) in hostless {
            let copy = copy || copies;
            let agent = &self.unplaced[index];
            let key = copied(format!("hostless:{}:{}", agent.provider, agent.pid), copy);
            rows.push(Row {
                key: key.clone(),
                parent: Some(parent.to_owned()),
                kind: Kind::Window,
                pane: None,
                archive: None,
                members: vec![],
                agents: vec![index],
                label: named(
                    &hostless_projects[index],
                    if agent.title.is_empty() {
                        agent.provider.to_string()
                    } else {
                        agent.title.clone()
                    },
                ),
            });
            beneath(Anchor::Hostless(index), &key, copy, &mut rows);
        }
        rows
    }
}

/// The members listed beneath each manager's row: panes, then agents
/// outside tmux, each marked when it is a copy, listed first beneath another
/// of its managers.
type Nested = HashMap<Anchor, Members>;

/// One manager's members: panes, then agents outside tmux, each with
/// whether it is a copy.
type Members = (Vec<(usize, bool)>, Vec<(usize, bool)>);

/// Between a copy's own key and the key of the row it is drawn beneath.
pub(super) const BENEATH: &str = "\x1ebeneath\x1e";

/// Where the chooser remembers the teams folded.
pub(super) const FOLDED_TEAMS: &str = "folded_teams";

/// The teams folded when a chooser last changed them.
pub(super) fn load_folded_teams() -> HashSet<String> {
    serde_json::from_value(remembered_value(FOLDED_TEAMS)).unwrap_or_default()
}

/// A folded team as its manager's row shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TeamFold {
    /// Everyone beneath the manager, at any depth.
    pub(super) members: usize,
    /// Approval when any of them waits on one, else Input when any asks.
    pub(super) needs: Option<State>,
}

/// The row a manager's members show beneath: its pane, or its agent outside tmux.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Anchor {
    Pane(usize),
    Hostless(usize),
}

/// A checkout's row: its folder's name, after its place when that is not
/// this worker.
pub(super) fn checkout_label(place: &str, path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);
    if place == vendetta_protocol::rpc::projects::HOST {
        name.to_owned()
    } else {
        format!("{place} · {name}")
    }
}
