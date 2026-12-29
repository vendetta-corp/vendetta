//! The jump dialog: every agent the chooser knows, live or exited, and every
//! project, ranked as the apps' switcher ranks them (`vendetta_kit::switcher`),
//! muted agents after the rest.
//! An agent opens the way Enter on its row does, its row selected first; a
//! project is selected in the tree.

use super::*;
use vendetta_kit::switcher::{Choice, rank};

/// How many entries the dialog lists.
const SHOWN: usize = 60;

/// Where the chooser remembers its visits, and how many.
const VISITS: &str = "switcher_visits";
const VISITS_KEPT: usize = 300;

/// The visits remembered: key to when, in milliseconds.
pub(super) fn load_visits() -> HashMap<String, i64> {
    remembered_value(VISITS)
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, at)| Some((key.clone(), at.as_i64()?)))
        .collect()
}

/// A project's key among the visits.
fn project_visit(name: &str) -> String {
    format!("project:{name}")
}

/// The dialog's query and the highlighted entry.
#[derive(Clone, Debug, Default)]
pub(super) struct Switcher {
    pub(super) query: String,
    pub(super) active: usize,
}

/// What an entry opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Goal {
    /// A history entry, by its index in `App::history`.
    Agent(usize),
    Project(String),
}

/// One entry as the dialog shows it.
pub(super) struct Entry {
    pub(super) title: String,
    /// An agent's project; empty for a project.
    pub(super) project: String,
    /// Where an agent runs (#381); empty for a project, or an agent unnamed.
    pub(super) place: String,
    pub(super) activity: i64,
    /// Its key among the visits.
    pub(super) visit: String,
    pub(super) exited: bool,
    /// An agent's state as the tree shows it; none for a project.
    pub(super) shown: Option<Shown>,
    pub(super) goal: Goal,
}

impl App {
    /// Every agent in the history, live or exited, and every project the
    /// tree lists or the history names, a project as active as its newest agent.
    pub(super) fn switcher_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        let mut projects: Vec<(String, i64)> = Vec::new();
        let mut project_seen = |name: &str, activity: i64| {
            if name.is_empty() {
                return;
            }
            match projects.iter_mut().find(|(known, _)| known == name) {
                Some((_, newest)) => *newest = (*newest).max(activity),
                None => projects.push((name.to_owned(), activity)),
            }
        };
        for (index, entry) in self.history.iter().enumerate() {
            let (place, name, _) = self.history_parts(entry, true);
            let project = self
                .panes
                .iter()
                .find(|pane| entry.matches_pane(pane))
                .map_or_else(
                    || self.entry_project(entry).to_owned(),
                    |pane| self.pane_project(pane).to_owned(),
                );
            let project = if project.is_empty() {
                place.trim().to_owned()
            } else {
                project
            };
            project_seen(&project, entry.updated_ms);
            let conversation = self.conversation(entry);
            // A conversation shows once, as its newest entry.
            if entries
                .iter()
                .any(|known: &Entry| known.visit == conversation)
            {
                continue;
            }
            entries.push(Entry {
                title: name,
                place: self
                    .place_of(entry.pid)
                    .map(|(_, full)| full)
                    .unwrap_or_default(),
                project,
                activity: entry.updated_ms,
                visit: conversation.clone(),
                exited: entry.exited,
                shown: (!entry.exited)
                    .then(|| self.teams.shown_of(Some(&conversation), entry.state)),
                goal: Goal::Agent(index),
            });
        }
        // The Master's header is no project: the Master is listed as an agent.
        for row in self
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Session && row.key != MASTER_GROUP)
        {
            project_seen(&row.label, 0);
        }
        for pane in &self.panes {
            project_seen(self.pane_project(pane), 0);
        }
        entries.extend(projects.into_iter().map(|(name, activity)| Entry {
            title: name.clone(),
            project: String::new(),
            place: String::new(),
            activity,
            visit: project_visit(&name),
            exited: false,
            shown: None,
            goal: Goal::Project(name),
        }));
        entries
    }

    /// The entries the query shows, best first.
    pub(super) fn switcher_shown(&self, query: &str) -> Vec<Entry> {
        let mut entries = self.switcher_entries();
        let choices: Vec<Choice> = entries
            .iter()
            .map(|entry| Choice {
                title: &entry.title,
                project: Some(entry.project.as_str()).filter(|p| !p.is_empty()),
                place: Some(entry.place.as_str()).filter(|p| !p.is_empty()),
                activity: entry.activity,
                exited: entry.exited,
                muted: matches!(entry.goal, Goal::Agent(_))
                    && self.teams.muted.contains(&entry.visit),
                is_project: matches!(entry.goal, Goal::Project(_)),
                visited: self.visits.get(&entry.visit).copied(),
                current: self.current_visit.as_ref() == Some(&entry.visit),
            })
            .collect();
        let order = rank(&choices, query, SHOWN);
        let mut taken: Vec<Option<Entry>> = entries.drain(..).map(Some).collect();
        order
            .into_iter()
            .filter_map(|index| taken[index].take())
            .collect()
    }

    /// Goes to what an entry names: an agent's row selected in the tree, its
    /// project and managers unfolded, then opened as Enter opens it; a
    /// project's row selected. `Some` is the pane to show as the chooser closes.
    pub(super) fn switch_to(&mut self, goal: &Goal, terminals: &Terminals) -> Option<TerminalRef> {
        self.mode = Mode::Normal;
        match goal {
            Goal::Project(name) => {
                self.select_project_named(name);
                self.visit(&[project_visit(name)]);
                None
            }
            Goal::Agent(index) => {
                let entry = self.history.get(*index)?.clone();
                self.focus = Focus::Tree;
                if !entry.exited
                    && let Some(pane) = self.panes.iter().position(|pane| entry.matches_pane(pane))
                {
                    if self.reveal(pane) {
                        return self.open_selected(terminals);
                    }
                    return Some(self.panes[pane].location());
                }
                // Outside tmux, or exited: its row in its project, else as
                // the history opens it.
                self.unfilter_to(&entry.project);
                let found = self.rows.iter().position(|row| {
                    row.archive == Some(*index)
                        || (!entry.exited
                            && row
                                .hostless()
                                .is_some_and(|i| self.unplaced[i].pid == entry.pid))
                });
                if let Some(row) = found {
                    self.selected = row;
                    self.keep_visible();
                    return self.open_selected(terminals);
                }
                if let Some(position) = self.history_rows.iter().position(|i| i == index) {
                    self.focus = Focus::History;
                    self.history_selected = position;
                    return self.open_selected(terminals);
                }
                if entry.exited {
                    match restore(terminals.socket(), &self.server, &entry) {
                        Ok(crate::launch_ui::LaunchedTarget::Pane(target)) => return Some(target),
                        Ok(crate::launch_ui::LaunchedTarget::Process(key)) => {
                            self.launched_target =
                                Some(crate::launch_ui::LaunchedTarget::Process(key));
                            self.changed();
                            self.reveal_launched();
                            return None;
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
                None
            }
        }
    }

    /// Remembers that these were shown now.
    pub(super) fn visit(&mut self, keys: &[String]) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |at| at.as_millis() as i64);
        for key in keys {
            self.visits.insert(key.clone(), now);
        }
        if self.visits.len() > VISITS_KEPT {
            let mut newest: Vec<(String, i64)> = self.visits.drain().collect();
            newest.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
            newest.truncate(VISITS_KEPT);
            self.visits = newest.into_iter().collect();
        }
        remember_value(VISITS, serde_json::json!(self.visits));
    }

    /// What a pane shows, as visits name it: its agents, or else its project.
    /// A project counts as visited only on its own, so the agents just
    /// visited stay ahead of their projects.
    pub(super) fn pane_visits(&self, index: usize) -> Vec<String> {
        let Some(pane) = self.panes.get(index) else {
            return Vec::new();
        };
        let agents: Vec<String> = pane
            .agents
            .iter()
            .filter_map(|agent| self.teams.key(agent).map(str::to_owned))
            .collect();
        if agents.is_empty() {
            vec![project_visit(self.pane_project(pane))]
        } else {
            agents
        }
    }

    /// Remembers the pane the chooser was opened from as the one shown now.
    pub(super) fn visit_origin(&mut self, index: usize) {
        let keys = self.pane_visits(index);
        self.current_visit = keys.first().cloned();
        self.visit(&keys);
    }

    /// Remembers the pane the chooser shows as it closes.
    pub(super) fn visit_target(&mut self, target: &TerminalRef) {
        if let Some(index) = self
            .panes
            .iter()
            .position(|pane| pane.location() == *target)
        {
            let keys = self.pane_visits(index);
            self.visit(&keys);
        }
    }

    /// Selects a project's row, its agents unfolded; a search or filter
    /// that hides it is cleared, as Esc clears them.
    fn select_project_named(&mut self, name: &str) {
        self.focus = Focus::Tree;
        self.unfilter_to(name);
        if let Some(row) = self
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == name)
        {
            self.selected = row;
            self.keep_visible();
        } else {
            self.error = format!("{name} is not in the tree.");
        }
    }

    /// Unfolds a project, clearing what hides it from the tree.
    pub(super) fn unfilter_to(&mut self, project: &str) {
        let key = project_key(project, &self.panes);
        self.expanded.insert(key, true);
        self.rebuild();
        if !self
            .rows
            .iter()
            .any(|row| row.kind == Kind::Session && row.label == project)
        {
            self.query.clear();
            self.search_scope = None;
            self.agent_filter = View::All;
            self.attention_only = false;
            self.rebuild();
        }
    }
}
