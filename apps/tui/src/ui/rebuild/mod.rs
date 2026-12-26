//! Rebuilding the tree's rows and the history from what the worker lists.

mod ended;
mod history;
mod sessions;
mod teams;

pub(super) use ended::ENDED_ROW;
pub(super) use teams::{Anchor, BENEATH, TeamFold, load_folded_teams};

use super::*;
use sessions::Collected;
use teams::{MemberTree, TeamsShown};

impl App {
    pub(in crate::ui) fn is_expanded(&self, key: &str) -> bool {
        self.expanded_as(key, self.agent_windows.contains(key))
    }

    /// Whether a row is unfolded; `agent_window` is a tab of several
    /// panes with an agent the chooser started, open by default with tabs.
    pub(in crate::ui) fn expanded_as(&self, key: &str, agent_window: bool) -> bool {
        // Finished one-time schedules stay folded unless opened or searched.
        if key.ends_with(PAST_SCHEDULES) {
            return !self.query.is_empty() || self.expanded.get(key).copied().unwrap_or(false);
        }
        // A project file's row, by its place: open while searching, as the
        // owner left it, or while the file needs them.
        if let Some(place) = key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX) {
            return !self.query.is_empty()
                || self.file_open.get(place).copied().unwrap_or_else(|| {
                    self.file_at(place)
                        .is_some_and(|file| file.opens_by_default())
                });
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

    pub(in crate::ui) fn rebuild(&mut self) {
        let (old, collected) = self.collect_sessions();
        let Collected {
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
        } = collected;
        let passes = |project: &str, searchable: &str| match &scope {
            Some(SearchScope::Projects) => {
                let name = project.folded();
                words.iter().all(|word| name.contains(word))
            }
            Some(SearchScope::Agents(only)) if project != only => true,
            _ => words.iter().all(|word| searchable.contains(word)),
        };
        let pane_key = |i: usize| {
            if masters[i] {
                MASTER_GROUP.to_owned()
            } else {
                project_keys[pane_projects[i].as_str()].clone()
            }
        };
        let TeamsShown {
            mut nested,
            moved,
            moved_hostless,
        } = self.teams_shown(&sessions, &hostless);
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
        for (session, mut members, session_name) in sessions {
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
                label: session_name,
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
            // A project's agents are listed beneath it, whatever checkout or
            // worktree each runs in, as the apps list them.
            {
                let parent = session.clone();
                for &index in hostless.get(&session).into_iter().flatten() {
                    if moved_hostless.contains(&index) {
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
                        let tree = MemberTree {
                            project: &hostless_projects[index],
                            project_keys: &project_keys,
                            hostless_projects: &hostless_projects,
                            nested: &nested,
                        };
                        rows.extend(self.member_rows(team, &key, &tree, 0, false));
                    }
                }
                let mut windows: std::collections::BTreeMap<(u32, String), Vec<usize>> =
                    std::collections::BTreeMap::new();
                for &i in &members {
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
                                let tree = MemberTree {
                                    project: &pane_projects[i],
                                    project_keys: &project_keys,
                                    hostless_projects: &hostless_projects,
                                    nested: &nested,
                                };
                                rows.extend(self.member_rows(team, &key, &tree, 0, false));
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
                            let tree = MemberTree {
                                project: &pane_projects[i],
                                project_keys: &project_keys,
                                hostless_projects: &hostless_projects,
                                nested: &nested,
                            };
                            rows.extend(self.member_rows(team, &pane_key, &tree, 0, false));
                        }
                    }
                }
            }
            // After its tabs: the chats only the apps still list.
            for chat in ended.get(&session).into_iter().flatten() {
                rows.push(self.ended_row(&session, chat));
            }
            let label = rows[first - 1].label.clone();
            for file in self.teams.files.iter().filter(|file| file.project == label) {
                // The file's own row, first in its project, holding its
                // schedules and the declared agents not running at its top.
                let place = file.place();
                let file_key = crate::project_file_ui::file_row_key(&place);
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
                                        .and_then(|source| self.file_of_schedule(source))
                                        .is_some_and(|source| std::ptr::eq(source, file))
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
                    // Found by the words its row shows and by the worker's code.
                    let reason = agent.reason.as_deref().unwrap_or_default();
                    let searchable = format!(
                        "{} {} {} {reason} {}",
                        agent.shown_name(),
                        agent.id,
                        agent.state,
                        vendetta_kit::files::reason_label(reason)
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
                        let key = crate::project_file_ui::row_key(&place, &manager);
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
                            key: crate::project_file_ui::row_key(&place, &agent.id),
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
            if self.config.sort == Sort::Steady {
                let project = rows.split_off(first);
                rows.extend(self.steady(project, &session, &[]));
            } else if self.projects_view() {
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
                    // A member's pane row that became its tab's row, as its team
                    // changed, or the other way, is the same tab.
                    let terminal = row_terminal(&key)?;
                    let same = |exact: bool| {
                        self.rows.iter().position(|r| {
                            row_terminal(&r.key).is_some_and(|other| {
                                if exact {
                                    other == terminal
                                } else {
                                    terminal_window(other) == terminal_window(terminal)
                                }
                            })
                        })
                    };
                    same(true).or_else(|| same(false))
                })
            })
            .unwrap_or(crate::select::within(self.selected, self.rows.len()));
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
}

/// The terminal a tab's or pane's row key names, `SERVER/WINDOW` or
/// `SERVER/WINDOW.PANE`, whatever project or manager it is beneath.
fn row_terminal(key: &str) -> Option<&str> {
    let own = key.split(BENEATH).next().unwrap_or(key);
    Some(own.rsplit_once('\x1f')?.1)
}

/// A row terminal's tab: `SERVER/WINDOW`.
fn terminal_window(terminal: &str) -> &str {
    match terminal.rsplit_once('/') {
        Some((_, window)) => match window.split_once('.') {
            Some((tab, _)) => &terminal[..terminal.len() - window.len() + tab.len()],
            None => terminal,
        },
        None => terminal,
    }
}
