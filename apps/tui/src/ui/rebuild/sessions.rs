//! Collecting, filtering, and sorting project sessions before building tree rows.

use super::super::*;

pub(super) struct Collected {
    pub pane_projects: Vec<String>,
    pub project_keys: HashMap<String, String>,
    pub masters: Vec<bool>,
    pub hostless_projects: Vec<String>,
    pub archives: HashMap<String, Vec<(u32, usize)>>,
    pub ended: HashMap<String, Vec<super::ended::Ended>>,
    pub crons: HashMap<String, Vec<usize>>,
    pub hostless: HashMap<String, Vec<usize>>,
    pub sessions: Vec<(String, Vec<usize>, String)>,
    pub hidden_match: bool,
    pub words: Vec<String>,
    pub scope: Option<SearchScope>,
}

impl App {
    pub(super) fn collect_sessions(&mut self) -> (Option<String>, Collected) {
        let old = self.rows.get(self.selected).map(|r| r.key.clone());
        self.agent_windows.clear();
        // The project each pane is listed under, by its record.
        let pane_projects: Vec<String> = self
            .panes
            .iter()
            .map(|pane| self.pane_project(pane).to_owned())
            .collect();
        let entry_projects: Vec<String> = self
            .history
            .iter()
            .map(|entry| self.entry_project(entry).to_owned())
            .collect();
        let mut project_keys: HashMap<String, String> = self
            .panes
            .iter()
            .map(|pane| {
                (
                    pane.session_name.clone(),
                    format!("{:?}/{}", pane.server, pane.session),
                )
            })
            .collect();
        for project in &pane_projects {
            project_keys
                .entry(project.clone())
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
        let words: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
        let scope = self.search_scope.clone();
        // A row of `project` that `searchable` describes passes the search: in
        // the projects view, by its project's name, or only within one project.
        let passes = |project: &str, searchable: &str| match &scope {
            Some(SearchScope::Projects) => {
                let name = project.folded();
                words.iter().all(|word| name.contains(word.as_str()))
            }
            Some(SearchScope::Agents(only)) if project != only => true,
            _ => words.iter().all(|word| searchable.contains(word.as_str())),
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
                "{} {} {} {} {} {} {} {} {} {}",
                entry_projects[i],
                entry.project,
                entry.tab,
                entry.title,
                entry.provider,
                entry.cwd,
                entry.pane,
                entry.detail,
                entry.activity().label(),
                // Where it runs finds it too (#381).
                self.place_of(entry.pid)
                    .map(|(_, full)| full)
                    .unwrap_or_default()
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
                        "{} {} {} {} {}",
                        a.provider,
                        a.state.label(),
                        a.detail,
                        a.title,
                        self.place_of(a.pid)
                            .map(|(_, full)| full)
                            .unwrap_or_default()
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
        let mut ended: HashMap<String, Vec<super::ended::Ended>> = HashMap::new();
        let mut ended_projects: HashMap<String, String> = HashMap::new();
        for (project, chat) in self.ended_to_list(&passes) {
            let session = group_key(&project);
            sessions.entry(session.clone()).or_default();
            ended_projects.insert(session.clone(), project);
            ended.entry(session).or_default().push(chat);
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
        // yet, shows its project, which a search finds by those agents too.
        let mut file_projects: HashMap<String, String> = HashMap::new();
        for file in &self.teams.files {
            let searchable = format!("{} {}", file.project, file.folder).folded();
            if (file.icon().is_none() && self.placeholders(file).next().is_none())
                || (self.attention_only && file.icon().is_none())
                || !(passes(&file.project, &searchable)
                    || self.placeholders(file).any(|agent| {
                        self.placeholder_listed(agent)
                            && passes(&file.project, &Self::placeholder_text(agent))
                    }))
            {
                continue;
            }
            let session = group_key(&file.project);
            sessions.entry(session.clone()).or_default();
            file_projects.insert(session, file.project.clone());
        }
        // Every sandbox project shows, agents or none, as the agents
        // filters and the needs-you filter allow an empty project to.
        let mut sandbox_projects: HashMap<String, String> = HashMap::new();
        if self.agent_filter == View::All && !self.attention_only {
            for project in &self.teams.sandbox_projects {
                if !passes(&project.name, &project.name.folded()) {
                    continue;
                }
                let session = group_key(&project.name);
                sessions.entry(session.clone()).or_default();
                sandbox_projects.insert(session, project.name.clone());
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
                        .find(|project| project_keys[*project] == session)
                })
                .or_else(|| file_projects.get(session).map(String::as_str))
                .or_else(|| sandbox_projects.get(session).map(String::as_str))
                .or_else(|| ended_projects.get(session).map(String::as_str))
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
                Sort::Steady => {
                    super::super::order::steady_projects(&self.teams.order, name_a, name_b)
                }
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
        let sessions = sessions
            .into_iter()
            .map(|(session, members)| {
                let label = session_name(&session, &members).to_owned();
                (session, members, label)
            })
            .collect();
        (
            old,
            Collected {
                pane_projects,
                project_keys,
                masters,
                hostless_projects,
                archives,
                ended,
                crons,
                hostless,
                sessions,
                hidden_match,
                words,
                scope,
            },
        )
    }
}
