//! The chooser: tree, selection, search, jump hints, commands, help, and rendering.

use crate::{
    chooser_layout::Panel,
    config::{Config, Expand, Focus, Sort, View},
    graphics::{IconRenderer, LargeIcon},
    keys::Action,
    preview::{Preview, Scroll},
    terminal::{Pane, Pin, TerminalRef, Terminals, Typed},
};
use anyhow::{Context, Result};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, MouseEventKind},
    execute,
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
    time::{Duration, Instant},
};
use vendetta_ui_common::team;

use crate::dialog::BLUE;
/// A manager's mark: its agents are listed beneath it.
/// A provider's glyph in its colour, as the chooser draws it: the harness's
pub(crate) use crate::dialog::MANAGER;
/// A member tag: its manager's color, quieter than the Manager tag.
pub(crate) use crate::dialog::MEMBER;
use crate::dialog::{FAINT, FG, GREEN, MUTED, PEACH, RED, SECONDARY, SECTION, YELLOW};
/// Row key suffix for a session's folded group of finished one-time schedules.
const PAST_SCHEDULES: &str = "\x1fpast-schedules";
/// What follows a project's key in its checkouts' rows' keys.
/// The key of the Master's own header, above Chats: its tabs and exited
/// conversations, which the worker marks `master`, whatever session holds them.
const MASTER_GROUP: &str = "master";
/// What the Master's header shows.
const MASTER_LABEL: &str = "Master";

use crate::project_file_ui::FileShown as _;
use vendetta_protocol::deletion::{Deletion, Kind, SelectionScope};
use vendetta_protocol::rpc::projects::ListedProject;
use vendetta_protocol::{State, agent::Agent};
use vendetta_ui_common::icons::{Icon, IconSet};

#[derive(Clone)]
struct Row {
    key: String,
    parent: Option<String>,
    kind: Kind,
    pane: Option<usize>,
    archive: Option<usize>,
    members: Vec<usize>,
    /// Agents outside tmux, as indices into `App::unplaced`.
    agents: Vec<usize>,
    label: String,
}

impl Row {
    /// The agent outside tmux that this tab-level row shows.
    fn hostless(&self) -> Option<usize> {
        (self.kind == Kind::Window)
            .then(|| self.agents.first().copied())
            .flatten()
    }

    fn target(&self, panes: &[Pane]) -> Option<TerminalRef> {
        let p = panes.get(self.pane?)?;
        Some(TerminalRef::new(
            p.server.clone(),
            match self.kind {
                // The Master's header opens its tab, not the Chats session holding it.
                Kind::Session if self.key == MASTER_GROUP => return Some(p.location()),
                // The session named as its project, else the one it is shown from.
                Kind::Session => {
                    return panes
                        .iter()
                        .find(|pane| pane.session_name == self.label)
                        .or(Some(p))
                        .map(|pane| TerminalRef::new(pane.server.clone(), pane.session.clone()));
                }
                Kind::Window if p.managed_project.is_some() => return Some(p.location()),
                Kind::Window => format!("{}:{}", p.session, p.window),
                Kind::Pane => format!("{}:{}.{}", p.session, p.window, p.id),
            },
        ))
    }
    fn rename_target(&self, panes: &[Pane]) -> Option<TerminalRef> {
        let selected = panes.get(self.pane?)?;
        if self.key == MASTER_GROUP {
            return None;
        }
        if self.kind == Kind::Window
            && panes.iter().any(|pane| {
                pane.server == selected.server
                    && pane.window == selected.window
                    && pane.project() != selected.project()
            })
        {
            return None;
        }
        match self.kind {
            Kind::Window => Some(TerminalRef::new(
                selected.server.clone(),
                format!("{}:{}", selected.session, selected.window),
            )),
            _ => self.target(panes),
        }
    }
}

#[derive(Clone)]
struct JumpHints {
    offset: usize,
    count: usize,
    origin: usize,
    labels: Vec<String>,
}

impl JumpHints {
    fn row(&self, index: usize) -> Option<usize> {
        (index < self.count).then(|| self.offset + (self.origin + index) % self.count)
    }

    fn label(&self, row: usize) -> String {
        row.checked_sub(self.offset)
            .filter(|visible| *visible < self.count)
            .map(|visible| self.labels[(visible + self.count - self.origin) % self.count].clone())
            .unwrap_or_default()
    }
}

/// What a search in the projects view filters: the projects, by name, or
/// the agents of the project with this name, leaving the others whole.
#[derive(Clone, PartialEq, Eq, Debug)]
enum SearchScope {
    Projects,
    Agents(String),
}

#[derive(Default)]
enum Mode {
    #[default]
    Normal,
    Search,
    Jump {
        input: String,
        hints: JumpHints,
    },
    Help,
    /// The jump dialog, over every agent and project.
    Switcher(switcher::Switcher),
    Rename(String),
    /// Naming the conversation `key`; empty restores its own title.
    Name {
        key: String,
        input: String,
    },
    Kill {
        deletion: Deletion,
        /// For a sandbox conversation, the worker's own plan, confirmed with
        /// `delete_history`; `deletion` then only shows it.
        sandbox_plan: Option<serde_json::Value>,
        /// Other workers' agents tagged with it, asked about once it is confirmed.
        elsewhere: Vec<TeamAgent>,
    },
    Stop(Vec<StopTarget>),
    /// Confirming a restart of one agent; `force` once the worker refused it
    /// as busy; `headless` when switching between headless and a terminal.
    Restart {
        target: StopTarget,
        force: bool,
        headless: Option<bool>,
    },
    /// Confirming that `manager` manages the tagged `members`.
    Absorb {
        manager: TeamAgent,
        members: Vec<TeamAgent>,
    },
    /// Confirming that these agents leave their teams, and managers' teams dissolve.
    Release(Vec<TeamAgent>),
    /// Confirming the deletion of other workers' agents, which each one's
    /// worker carries out (`delete_agent`).
    DeleteElsewhere(Vec<TeamAgent>),
    /// Confirming a decision about a project's `vendetta.toml`.
    ProjectFile(crate::project_file_ui::Confirm),
    /// What a project's `vendetta.toml` declares and where it stands, by folder.
    FileInfo(String),
    /// An agent's open question or approval, answered in place.
    Peek(Box<states::Peek>),
    /// Confirming that the tagged agents' open approvals are allowed once.
    Approve(Box<states::Approving>),
}

/// What a launch or resume started, until the list shows it.
#[derive(Clone)]
struct AwaitedStart {
    target: crate::launch_ui::LaunchedTarget,
    /// Started from the Chats view: its chat opens too.
    opens_chat: bool,
}

impl AwaitedStart {
    fn resumed(process: String) -> Self {
        Self {
            target: crate::launch_ui::LaunchedTarget::Process(process),
            opens_chat: false,
        }
    }
}

struct App {
    panes: Vec<Pane>,
    /// Agents that no tmux pane holds.
    unplaced: Vec<Agent>,
    /// Set once a desktop window was raised in place of a tmux target.
    close: bool,
    schedules: Vec<vendetta_schedule::Record>,
    schedule_runs: Vec<vendetta_schedule::Run>,
    scheduler_running: bool,
    schedule_manager: Option<crate::scheduling_ui::Manager>,
    /// Stop results arrive here while agents shut down.
    stopping: Option<mpsc::Receiver<(bool, String)>>,
    /// What a confirmed deletion's reply says goes on arrives here.
    deleting: Option<(Deletion, mpsc::Receiver<Result<Option<String>>>)>,
    /// A restart's outcome arrives here.
    restarting: Option<mpsc::Receiver<Restarted>>,
    /// Who manages whom, as the worker lists it.
    teams: Teams,
    /// A team change's outcome arrives here.
    team_change: Option<mpsc::Receiver<TeamOutcome>>,
    /// What a decision about a project file, or a declared agent's start, did
    /// arrives here.
    file_change: Option<mpsc::Receiver<Result<String, String>>>,
    /// A mute's outcome arrives here.
    muting: Option<mpsc::Receiver<MarkOutcome>>,
    /// A keep's outcome arrives here.
    keeping: Option<mpsc::Receiver<MarkOutcome>>,
    /// A pin's outcome arrives here.
    pinning: Option<mpsc::Receiver<order::PinOutcome>>,
    /// A finished deletion or pin changed the list, which does not show it yet.
    rows_stale: bool,
    /// When the chooser last took a change it asked the worker for (a mark,
    /// a pin, a team change, a launch): a listing asked for before it may
    /// predate the change, and is dropped rather than undo it.
    changed_at: Option<Instant>,
    /// Asks the worker's reader for a listing now, after such a change.
    reread: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// A completed action's outcome, shown in the footer until the next key.
    notice: String,
    /// A completed action's caveat, such as a manager that was not told.
    warning: String,
    /// Why the worker, which the chooser's actions go through, is unavailable.
    worker_error: Option<String>,
    /// The worker still runs a binary an install has since replaced.
    worker_outdated: bool,
    hub: crate::tasks_ui::Hub,
    hub_refresh: Option<mpsc::SyncSender<()>>,
    tasks_screen: Option<crate::tasks_ui::Screen>,
    /// The By state view, shown in place of the lists.
    by_state: Option<states::StateView>,
    overview: Option<crate::pages_ui::Screen>,
    /// The Chats view, kept once opened so its link stays up.
    pub(crate) chats: Option<crate::chat::ChatView>,
    /// Those of the computers the owner left for another, by [`Config::host`].
    chats_left: std::collections::HashMap<Option<String>, crate::chat::ChatView>,
    /// Whether the owner is at the chooser.
    pub(crate) presence: crate::chat::presence::Presence,
    /// Whether the Chats view shows, in place of the agents.
    pub(crate) chats_shown: bool,
    /// The preview shows the selected agent's chat in place of its terminal.
    pub(crate) chat_panel: bool,
    /// The preview's chat takes the keys.
    pub(crate) chat_typing: bool,
    /// The conversation the preview's chat was last opened for.
    pub(crate) chat_panel_key: Option<String>,
    /// Where New agent from the Chats view starts: its project and folder.
    chat_place: Option<(String, String)>,
    launch_dialog: Option<crate::launch_ui::Dialog>,
    /// Enter asked for the launch dialog: on a sandbox project with
    /// nothing here to open.
    new_agent_wanted: bool,
    /// A manager's "Team model & effort".
    team_dialog: Option<crate::launch_ui::TeamDialog>,
    session_dialog: Option<crate::session_ui::Dialog>,
    /// The selected project's editor: its name, colour, and default place.
    project_dialog: Option<crate::project_ui::Dialog>,
    launched: Option<AwaitedStart>,
    // The project the chooser was opened from keeps its header even without agents.
    origin_project: Option<String>,
    server: String,
    history: Vec<vendetta_protocol::history::Entry>,
    deleted_history: HashSet<(String, String, u32, String)>,
    /// Their conversations, which the apps may still list as ended.
    deleted_chats: HashSet<String>,
    history_rows: Vec<usize>,
    /// The agent of each row in `history_rows`, by which a rebuild finds the
    /// selected one again.
    history_keys: Vec<(String, String, u32, String)>,
    /// Whether the worker has listed the history yet; until then it is a
    /// snapshot's.
    history_listed: bool,
    history_selected: usize,
    history_offset: usize,
    history_height: usize,
    history_area: Rect,
    /// Where the muted agents start in `history_rows`, below a Muted line; none
    /// unless both groups have rows.
    history_muted_from: Option<usize>,
    focus: Focus,
    rows: Vec<Row>,
    selected: usize,
    offset: usize,
    height: usize,
    expanded: HashMap<String, bool>,
    /// Each project file's row the owner opened or folded, by its place; the
    /// rest open while their file needs the owner.
    file_open: HashMap<String, bool>,
    /// `file_open` changed since it was saved.
    file_open_changed: bool,
    // Native Agents windows holding several panes expand by default with tabs.
    agent_windows: HashSet<String>,
    tags: HashSet<String>,
    query: String,
    agent_filter: View,
    attention_only: bool,
    /// Exited conversations are hidden from the tree and history; the
    /// chooser remembers it.
    hide_exited: bool,
    /// Until the first panes and agents arrive: the lists say nothing yet.
    reading: bool,
    /// When this chooser's device last showed each agent and project, as the
    /// jump dialog orders them.
    visits: HashMap<String, i64>,
    /// The agent, or else project, the chooser was opened from.
    current_visit: Option<String>,
    /// Managers whose teams the owner folded, by conversation; remembered.
    folded_teams: HashSet<String>,
    /// What each folded team's manager row shows, by manager.
    team_folds: HashMap<String, rebuild::TeamFold>,
    /// The search matched only rows the view or the needs-you filter hides.
    hidden_matches: bool,
    reverse: bool,
    mode: Mode,
    help_scroll: u16,
    help_max_scroll: u16,
    icons: IconSet,
    large_icons: LargeIcons,
    /// Kitty graphics, once checked: chats draw photos inline with them.
    graphics: Option<crate::graphics::Graphics>,
    config: Config,
    error: String,
    preview: Option<Preview>,
    interaction: Option<Pin>,
    preview_error: String,
    preview_scroll: Scroll,
    preview_area: Rect,
    /// The screen as last drawn: whether the preview fits on it.
    screen: Size,
    /// The pane and size the preview last asked its host to fit, and when.
    preview_fit: Option<(TerminalRef, u16, u16, Instant)>,
    /// The chooser's own viewport, which may show a window the preview sizes.
    viewport: Option<String>,
    /// The pane whose window the preview may hold sized while this viewport
    /// shows it: put back as the preview leaves that window and as the chooser
    /// closes ([`event_loop::Unfit`]).
    held_fit: std::rc::Rc<std::cell::RefCell<Option<TerminalRef>>>,
    preview_pane: Option<TerminalRef>,
    /// The previewed sandbox agent's handle on the chooser's connection.
    /// A sandbox agent's screen, captured off this thread.
    sandbox_screens: Option<crate::sandboxes_ui::Screens>,
    preview_time: Instant,
    /// The tree, or in the projects view the selected project's agents.
    tree_area: Rect,
    /// The projects view's list of projects, and its scroll.
    projects_area: Rect,
    projects_offset: usize,
    projects_height: usize,
    /// The agent row last selected in each project, by their keys, which the
    /// projects view returns to.
    agent_memory: HashMap<String, String>,
    /// The list a search in the projects view filters, from where it began.
    search_scope: Option<SearchScope>,
    /// Wakes the event loop when background work, such as the overview's, has
    /// something new to draw.
    wake: Option<mpsc::SyncSender<()>>,
}

impl App {
    fn new(config: Config) -> Self {
        Self {
            panes: vec![],
            unplaced: vec![],
            close: false,
            schedules: vec![],
            schedule_runs: vec![],
            scheduler_running: false,
            schedule_manager: None,
            stopping: None,
            deleting: None,
            restarting: None,
            teams: Teams::default(),
            team_change: None,
            file_change: None,
            muting: None,
            keeping: None,
            pinning: None,
            rows_stale: false,
            changed_at: None,
            reread: std::sync::Arc::default(),
            notice: String::new(),
            warning: String::new(),
            worker_error: None,
            worker_outdated: false,
            hub: crate::tasks_ui::Hub::Off,
            hub_refresh: None,
            tasks_screen: None,
            by_state: None,
            overview: None,
            chats: None,
            chats_left: Default::default(),
            presence: Default::default(),
            chats_shown: false,
            chat_panel: config.preview.show == crate::config::PreviewShow::Chat,
            chat_typing: false,
            chat_panel_key: None,
            chat_place: None,
            launch_dialog: None,
            new_agent_wanted: false,
            team_dialog: None,
            session_dialog: None,
            project_dialog: None,
            launched: None,
            origin_project: None,
            server: String::new(),
            history: vec![],
            deleted_history: HashSet::new(),
            deleted_chats: HashSet::new(),
            history_rows: vec![],
            history_listed: false,
            history_keys: Vec::new(),
            history_selected: 0,
            history_offset: 0,
            history_height: 20,
            history_area: Rect::default(),
            history_muted_from: None,
            focus: if config.history.enabled && config.layout.has(Panel::History) {
                config.focus
            } else {
                Focus::Tree
            },
            rows: vec![],
            selected: 0,
            offset: 0,
            height: 20,
            expanded: HashMap::new(),
            file_open: HashMap::new(),
            file_open_changed: false,
            agent_windows: HashSet::new(),
            tags: HashSet::new(),
            query: String::new(),
            agent_filter: config.view.clone(),
            attention_only: false,
            hide_exited: false,
            reading: false,
            visits: HashMap::new(),
            current_visit: None,
            folded_teams: HashSet::new(),
            team_folds: HashMap::new(),
            hidden_matches: false,
            reverse: false,
            mode: Mode::Normal,
            help_scroll: 0,
            help_max_scroll: 0,
            // `run` reads the fonts, or what it remembers of them.
            icons: IconSet::with_ranges(config.icons, Vec::new()),
            large_icons: LargeIcons::new(),
            graphics: None,
            config,
            error: String::new(),
            preview: None,
            interaction: None,
            preview_error: String::new(),
            preview_scroll: Scroll::default(),
            preview_area: Rect::default(),
            screen: Size::default(),
            preview_fit: None,
            viewport: None,
            held_fit: Default::default(),
            preview_pane: None,
            sandbox_screens: None,
            preview_time: Instant::now() - Duration::from_secs(10),
            tree_area: Rect::default(),
            projects_area: Rect::default(),
            projects_offset: 0,
            projects_height: 20,
            agent_memory: HashMap::new(),
            search_scope: None,
            wake: None,
        }
    }

    fn preview_visible(&self, width: u16, height: u16) -> bool {
        self.interaction.is_some()
            || (self.config.preview.enabled
                && width >= self.config.preview.min_width
                && !self.config.compact.active(width, height)
                && self.previews_selection())
    }

    fn preview_return_keys(&self) -> String {
        [Action::PreviewEnter, Action::PreviewExit]
            .map(|action| self.config.keys.label(action))
            .into_iter()
            .filter(|keys| !keys.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    }

    fn selected_history(&self) -> Option<&vendetta_protocol::history::Entry> {
        self.history_rows
            .get(self.history_selected)
            .map(|i| &self.history[*i])
    }

    fn selected_entry(&self) -> Option<&vendetta_protocol::history::Entry> {
        if self.focus == Focus::History {
            self.selected_history()
        } else {
            self.rows
                .get(self.selected)
                .and_then(|row| row.archive)
                .and_then(|index| self.history.get(index))
        }
    }

    /// Whether what is open names rows by where they are, as jump hints do,
    /// or acts on the selected one: the list then waits to change.
    pub(in crate::ui) fn rows_held(&self) -> bool {
        matches!(
            self.mode,
            Mode::Jump { .. }
                | Mode::Kill { .. }
                | Mode::Stop(_)
                | Mode::Restart { .. }
                | Mode::Rename(_)
                | Mode::Name { .. }
                | Mode::Absorb { .. }
                | Mode::Release(_)
                | Mode::DeleteElsewhere(_)
                | Mode::ProjectFile(_)
        )
    }

    /// Shows what a finished deletion or pin changed in the list, once
    /// nothing holds its rows.
    pub(in crate::ui) fn settle_rows(&mut self) {
        if !self.rows_stale || self.rows_held() {
            return;
        }
        self.rows_stale = false;
        let deleted = &self.deleted_history;
        self.history
            .retain(|entry| !deleted.contains(&entry.agent_key()));
        self.rebuild();
    }

    /// The conversation renaming the selected row names, by key, and its title
    /// now: a history entry, or the one agent a tab or pane row shows.
    fn name_subject(&self) -> Option<(String, String)> {
        if let Some(entry) = self.selected_entry() {
            return Some((self.conversation(entry), entry.title.clone()));
        }
        let row = self.rows.get(self.selected)?;
        if row.kind == Kind::Session {
            return None;
        }
        let mut agents = row
            .members
            .iter()
            .flat_map(|&member| &self.panes[member].agents)
            .chain(row.agents.iter().map(|&index| &self.unplaced[index]));
        let agent = agents.next()?;
        if agents.next().is_some() {
            return None;
        }
        let key = match self.sandbox(agent.pid) {
            Some(_) => self.teams.key(agent)?.to_owned(),
            None => crate::ui::live_key(agent.provider.as_str(), agent.pid, &agent.session_id),
        };
        Some((key, agent.title.clone()))
    }

    /// Whether a project row has a sandbox's agents or conversations, or is
    /// a sandbox project.
    fn row_has_sandbox(&self, row: &Row) -> bool {
        self.row_sandboxes(row).next().is_some() || self.row_container(row).is_some()
    }

    /// The sandbox project a project row is.
    fn row_container(&self, row: &Row) -> Option<&crate::sandboxes_ui::Project> {
        (row.kind == Kind::Session && row.key != MASTER_GROUP)
            .then(|| self.teams.sandbox_project(&row.label))
            .flatten()
    }

    /// A row's sandbox agents and, for a project row, its sandbox conversations.
    fn row_sandboxes<'a>(
        &'a self,
        row: &'a Row,
    ) -> impl Iterator<Item = &'a crate::sandboxes_ui::SandboxAgent> + 'a {
        row.agents
            .iter()
            .filter_map(|&index| self.sandbox(self.unplaced[index].pid))
            .chain(
                self.teams.sandboxes.values().filter(move |sandbox| {
                    row.kind == Kind::Session && sandbox.project == row.label
                }),
            )
    }

    /// A history entry's conversation key: a sandbox's as the worker lists it.
    fn conversation(&self, entry: &vendetta_protocol::history::Entry) -> String {
        match self.sandbox(entry.pid) {
            Some(sandbox) => sandbox.conversation_key.clone(),
            None => entry.conversation(),
        }
    }

    /// What renaming the selected row renames, and its name now, which the
    /// rename starts from.
    fn rename_subject(&self) -> Option<(String, String)> {
        let row = self.rows.get(self.selected)?;
        row.rename_target(&self.panes)?;
        let pane = self.panes.get(row.pane?)?;
        Some(match row.kind {
            Kind::Session => (
                format!("session {}", pane.session_name),
                pane.session_name.clone(),
            ),
            Kind::Window => (
                format!("tab {}:{}", pane.session_name, pane.window_index),
                pane.window_name.clone(),
            ),
            Kind::Pane => (
                format!(
                    "pane {}:{}.{} title",
                    pane.session_name, pane.window_index, pane.index
                ),
                pane.title.clone(),
            ),
        })
    }

    /// Whether a search or the needs-you filter is on; the view is not one.
    fn filtered(&self) -> bool {
        !self.query.trim().is_empty() || self.attention_only
    }

    /// Clear the search and the needs-you filter, and show every project:
    /// the way to reach one with no agent, whatever the configured view.
    fn clear_filters(&mut self) {
        self.query.clear();
        self.search_scope = None;
        self.agent_filter = View::All;
        self.attention_only = false;
        self.rebuild();
    }

    /// The project and folder a new agent starts in from the selection: its
    /// history entry, pane, agent, or schedule, else those of the project it
    /// is under, such as past schedules'.
    fn launch_place(&self) -> Option<(String, String)> {
        if let Some(place) = &self.chat_place {
            return Some(place.clone());
        }
        if let Some(entry) = self.selected_entry() {
            return Some((self.entry_project(entry).to_owned(), entry.cwd.clone()));
        }
        if let Some(pane) = self.selected_pane() {
            return Some((self.pane_project(pane).to_owned(), pane.cwd.clone()));
        }
        let mut row = self.rows.get(self.selected)?;
        loop {
            if let Some(&index) = row.agents.first() {
                let agent = &self.unplaced[index];
                return Some((self.unplaced_project(agent), agent.cwd.clone()));
            }
            if let Some(pane) = row.pane.and_then(|index| self.panes.get(index)) {
                return Some((self.pane_project(pane).to_owned(), pane.cwd.clone()));
            }
            // A schedule, or the first of those grouped under this row.
            let schedule = self.rows.iter().find_map(|candidate| {
                let id = candidate.key.strip_prefix("cron:")?;
                (candidate.key == row.key || candidate.parent.as_deref() == Some(&row.key))
                    .then(|| {
                        self.schedules
                            .iter()
                            .find(|record| record.schedule.id == id)
                    })
                    .flatten()
            });
            if let Some(record) = schedule {
                return Some((
                    record.schedule.tmux_session.clone(),
                    record.schedule.cwd.clone(),
                ));
            }
            // A sandbox project with nothing beneath it: its repository
            // here, which the worker replaces with the sandbox's clone.
            if let Some(project) = self.row_container(row) {
                return Some((project.name.clone(), project.repo.clone()));
            }
            let parent = row.parent.as_deref()?;
            row = self.rows.iter().find(|candidate| candidate.key == parent)?;
        }
    }

    /// Where a new session starts: the selection's folder, unless that is a
    /// sandbox's: a sandbox conversation's folder is inside it, and a host
    /// pane may be in its clone, whose hooks and git config are the sandbox's.
    fn session_cwd(&self) -> Option<String> {
        self.selected_entry()
            .filter(|entry| !crate::sandboxes_ui::is_handle(entry.pid))
            .map(|entry| entry.cwd.as_str())
            .or_else(|| self.selected_pane().map(|pane| pane.cwd.as_str()))
            .filter(|cwd| !cwd.is_empty() && crate::sandboxes_ui::host_cwd(cwd).is_ok())
            .map(str::to_owned)
    }

    fn selected_pane(&self) -> Option<&Pane> {
        if let Some(target) = &self.interaction {
            return self.panes.iter().find(|p| target.matches(p));
        }
        if self.focus == Focus::History {
            let entry = self.selected_history()?;
            self.panes.iter().find(|p| entry.matches_pane(p) && !p.dead)
        } else {
            self.rows
                .get(self.selected)
                .and_then(|row| row.pane)
                .and_then(|index| self.panes.get(index))
        }
    }

    /// The sandbox agent or conversation `pid` names, when it is a handle.
    fn sandbox(&self, pid: u32) -> Option<&crate::sandboxes_ui::SandboxAgent> {
        self.teams.sandboxes.get(&pid)
    }

    /// Where the agent or conversation `pid` runs (#381), as the apps name it:
    /// `(short, full)`, as `arch/home` and `arch · sandbox home`, a run's mark
    /// before its name; none for a host's own agent off a coordinator.
    fn place_of(&self, pid: u32) -> Option<(String, String)> {
        let (worker, sandbox) = match self.sandbox(pid) {
            Some(agent) => (
                agent
                    .worker
                    .clone()
                    .or_else(|| self.teams.own_worker.clone()),
                Some(agent.name.clone()).filter(|name| !name.is_empty()),
            ),
            None => (self.teams.own_worker.clone(), None),
        };
        let mark = worker
            .as_ref()
            .and_then(|name| self.icons.glyph(&self.teams.run_workers.get(name)?.glyph));
        let worker = match mark {
            Some(glyph) => worker.map(|name| format!("{glyph} {name}")),
            None => worker,
        };
        let short = vendetta_kit::place::short(worker.clone(), sandbox.clone())?;
        Some((short, vendetta_kit::place::full(worker, sandbox)?))
    }

    /// Where a row's one agent runs, as `place_of` names it.
    fn row_place(&self, row: &Row) -> Option<(String, String)> {
        let mut agents = row_agents(row, &self.panes, &self.unplaced);
        let agent = agents.next()?;
        if agents.next().is_some() {
            return None;
        }
        self.place_of(agent.pid)
    }

    /// The project an agent outside tmux is listed under: its git project, or
    /// a sandbox agent's host project, since its folder is the sandbox's clone.
    fn unplaced_project(&self, agent: &vendetta_protocol::agent::Agent) -> String {
        if let Some((record, _)) = self.teams.agent_record(agent) {
            return record.record.name.clone();
        }
        match self.sandbox(agent.pid) {
            Some(sandbox) => sandbox.project.clone(),
            None => vendetta_protocol_rt::project(&agent.cwd),
        }
    }

    /// The record a pane is in: its agent's, else the one whose checkout
    /// holds its folder. A pane's tmux session never names its project.
    fn pane_record(&self, pane: &Pane) -> Option<&ListedProject> {
        pane.agents
            .iter()
            .find_map(|agent| self.teams.agent_record(agent).map(|(record, _)| record))
            .or_else(|| self.teams.record_at(&pane.cwd).map(|(record, _)| record))
    }

    /// The project a pane is listed under: its record's name, else, with no
    /// record, its session's.
    fn pane_project<'a>(&'a self, pane: &'a Pane) -> &'a str {
        self.pane_record(pane)
            .map_or(pane.project(), |record| record.record.name.as_str())
    }

    /// The project a history entry is listed under: its record's name, else
    /// the session or folder it recorded.
    fn entry_project<'a>(&'a self, entry: &'a vendetta_protocol::history::Entry) -> &'a str {
        self.teams
            .entry_record(entry)
            .map_or(entry.project.as_str(), |(record, _)| {
                record.record.name.as_str()
            })
    }

    /// The received agent, conversation, or project the selection is, with
    /// whether it is a live agent.
    fn selected_received(&self) -> Option<(&crate::sandboxes_ui::SandboxAgent, bool)> {
        if let Some(entry) = self.selected_entry() {
            return self
                .sandbox(entry.pid)
                .filter(|sandbox| sandbox.shared.is_some())
                .map(|sandbox| (sandbox, !entry.exited));
        }
        if let Some(found) = self.selected_hostless() {
            return self
                .sandbox(found.pid)
                .filter(|sandbox| sandbox.shared.is_some())
                .map(|sandbox| (sandbox, true));
        }
        let row = self
            .rows
            .get(self.selected)
            .filter(|_| self.focus == Focus::Tree)?;
        if row.kind != Kind::Session {
            return None;
        }
        self.row_sandboxes(row)
            .find(|sandbox| sandbox.shared.is_some())
            .map(|sandbox| (sandbox, false))
    }

    /// The open launch dialog takes the projects as listed now.
    fn relist_launch(&mut self) {
        use crate::launch_ui::ShareGone;
        let Some(dialog) = &mut self.launch_dialog else {
            return;
        };
        let teams = &self.teams;
        if let Some((person, project)) = dialog.sharer() {
            let mut states = teams
                .sandboxes
                .values()
                .filter(|agent| agent.sharer_project == project)
                .filter_map(|agent| agent.shared.as_ref())
                .filter(|shared| shared.person == person)
                .map(|shared| ShareGone::of(shared.state))
                .peekable();
            if states.peek().is_none() {
                let share = teams
                    .received
                    .iter()
                    .find(|share| share.person == person && share.project == project);
                match share {
                    Some(share) => dialog.sharer_gone(ShareGone::of(share.state)),
                    None if teams.shares_read => dialog.sharer_gone(Some(ShareGone::Ended)),
                    None => {}
                }
            } else {
                let away = states.all(|gone| gone.is_some());
                dialog.sharer_gone(away.then_some(ShareGone::Unreachable));
            }
            return;
        }
        dialog.relist(
            &teams.projects,
            teams
                .sandboxes_read
                .then_some(teams.sandbox_projects.as_slice()),
            (
                crate::launch_ui::run_words(&teams.runs),
                teams.run_worker_names(),
            ),
        );
    }

    /// The tagged rows' received agents.
    fn tagged_received(&self) -> Option<&crate::sandboxes_ui::SandboxAgent> {
        self.rows
            .iter()
            .filter(|row| self.tags.contains(&row.key))
            .filter_map(|row| row.hostless())
            .filter_map(|index| self.sandbox(self.unplaced[index].pid))
            .find(|sandbox| sandbox.shared.is_some())
    }

    /// Why `action` does nothing on what another person shares with this one,
    /// said before anything is sent: what the sharer keeps, and anything while
    /// their Vendetta does not answer. The sharer's worker checks again, and decides.
    fn share_refusal(&self, action: Action) -> Option<String> {
        let tagged = matches!(
            action,
            Action::CloseTagged | Action::Stop | Action::Keep | Action::Absorb | Action::Release
        )
        .then(|| self.tagged_received())
        .flatten();
        let (sandbox, live) = match self.selected_received() {
            Some(found) => found,
            None => (tagged?, true),
        };
        let shared = sandbox.shared.as_ref()?;
        let by = clean(&shared.by);
        let unreachable = shared.state == vendetta_protocol::SharedState::Unreachable;
        Some(match action {
            Action::Close
            | Action::CloseTagged
            | Action::Stop
            | Action::Restart
            | Action::SwitchHeadless => format!(
                "{by} stops and deletes their own agents; you can leave the share in the apps."
            ),
            Action::Rename
            | Action::Keep
            | Action::Absorb
            | Action::Release
            | Action::TeamChoice => {
                format!("That is for your own agents, not ones {by} shares with you.")
            }
            Action::Schedule => {
                format!("Schedules stay with their owner; {by}'s agents cannot be scheduled here.")
            }
            Action::Trust => format!("{by}'s project file is theirs to trust."),
            Action::NewAgent if unreachable => format!("{by}'s Vendetta is not reachable."),
            Action::Confirm if live => format!(
                "{by}'s agents run on their host: the preview shows its screen, and the apps open its chat."
            ),
            Action::Confirm if self.selected_entry().is_none() => {
                format!("{by}'s project has no session here; its agents are listed beneath it.")
            }
            Action::Confirm if unreachable => format!("{by}'s Vendetta is not reachable."),
            _ => return None,
        })
    }

    /// The selected live sandbox agent, in either view.
    fn selected_sandbox(&self) -> Option<&crate::sandboxes_ui::SandboxAgent> {
        self.selected_hostless()
            .and_then(|found| self.sandbox(found.pid))
    }

    /// The selected agent that runs outside tmux, in either view.
    fn selected_hostless(&self) -> Option<&Agent> {
        match self.focus {
            Focus::Tree => {
                let index = self.rows.get(self.selected).and_then(Row::hostless)?;
                self.unplaced.get(index)
            }
            Focus::History => {
                let entry = self
                    .selected_history()
                    .filter(|entry| live_unplaced(entry))?;
                self.unplaced.iter().find(|found| {
                    found.pid == entry.pid && found.provider.as_str() == entry.provider
                })
            }
        }
    }

    fn selected_target(&self) -> Option<TerminalRef> {
        if self.focus == Focus::History {
            self.selected_pane().map(Pane::location)
        } else {
            self.rows
                .get(self.selected)
                .and_then(|row| row.target(&self.panes))
        }
    }

    fn projects_view(&self) -> bool {
        self.config.layout.projects()
    }

    /// What the mute key does to the selection, for the footer.
    fn mute_hint(&self) -> &'static str {
        self.mark_hint(Mark::Mute)
    }

    /// What the keep key does to the selection, for the footer.
    fn keep_hint(&self) -> &'static str {
        self.mark_hint(Mark::Keep)
    }

    fn mark_hint(&self, mark: Mark) -> &'static str {
        let agents = self.selected_team_agents();
        let set = mark.set(&self.teams);
        let (on, off) = mark.words().hints;
        if !agents.is_empty() && agents.iter().all(|agent| set.contains(&agent.key)) {
            off
        } else {
            on
        }
    }

    /// What the history key switches between, for the footer.
    fn focus_hint(&self) -> &'static str {
        match self.list_panel() {
            Panel::Projects => "projects/history",
            Panel::Agents => "agents/history",
            _ => "tree/history",
        }
    }

    /// Whether history has a place and is on.
    fn history_shown(&self) -> bool {
        self.config.history.enabled && self.config.layout.has(Panel::History)
    }

    /// The list the selection is in: the tree, or in the projects view the
    /// projects or the selected project's agents.
    fn list_panel(&self) -> Panel {
        if !self.projects_view() {
            Panel::Tree
        } else if self.on_project() {
            Panel::Projects
        } else {
            Panel::Agents
        }
    }

    fn on_project(&self) -> bool {
        self.rows
            .get(self.selected)
            .is_some_and(|row| row.kind == Kind::Session)
    }

    /// The project row the selection is in.
    fn current_project(&self) -> Option<usize> {
        let last = self.selected.min(self.rows.len().checked_sub(1)?);
        self.rows[..=last]
            .iter()
            .rposition(|row| row.kind == Kind::Session)
    }

    fn project_rows(&self) -> Vec<usize> {
        (0..self.rows.len())
            .filter(|i| self.rows[*i].kind == Kind::Session)
            .collect()
    }

    /// The rows beneath the selected project's header.
    fn agent_rows(&self) -> Vec<usize> {
        self.current_project()
            .map_or_else(Vec::new, |project| self.beneath(project).collect())
    }

    /// The rows beneath the project header at `project`.
    fn beneath(&self, project: usize) -> std::ops::Range<usize> {
        let end = self.rows[project + 1..]
            .iter()
            .position(|row| row.kind == Kind::Session)
            .map_or(self.rows.len(), |next| project + 1 + next);
        project + 1..end
    }

    /// How many of a project's agents are in each state, in `STATES` order,
    /// and how many of its conversations exited.
    fn project_counts(&self, project: usize) -> [usize; STATES.len() + 1] {
        let mut counts = [0; STATES.len() + 1];
        for agent in row_agents(&self.rows[project], &self.panes, &self.unplaced) {
            let shown = self.teams.shown(agent);
            if let Some(i) = STATES.iter().position(|state| *state == shown) {
                counts[i] += 1;
            }
        }
        counts[STATES.len()] = self
            .beneath(project)
            .filter(|i| self.rows[*i].archive.is_some() || self.rows[*i].key.starts_with(ENDED_ROW))
            .count();
        counts
    }

    /// Whether opening the selection goes into a project's agents: in the
    /// projects view, from a project that lists any.
    /// Whether Enter on the selection opens the launch dialog: a container
    /// project's row with no host pane of its project to show.
    fn opens_new_agent(&self) -> bool {
        self.focus == Focus::Tree
            && self.rows.get(self.selected).is_some_and(|row| {
                row.target(&self.panes).is_none() && self.row_container(row).is_some()
            })
    }

    fn opens_agents(&self) -> bool {
        self.projects_view()
            && self.focus == Focus::Tree
            && self.on_project()
            && self
                .current_project()
                .is_some_and(|project| !self.beneath(project).is_empty())
    }

    /// Whether the selection has a terminal worth previewing. The projects
    /// view previews only a live agent; the tree, any pane.
    fn previews_selection(&self) -> bool {
        if !self.projects_view() || self.selection_detail().is_some() {
            return true;
        }
        match self.focus {
            Focus::History => self.selected_history().is_some_and(|entry| !entry.exited),
            Focus::Tree => self.rows.get(self.selected).is_some_and(|row| {
                row.kind != Kind::Session
                    && row_agents(row, &self.panes, &self.unplaced)
                        .next()
                        .is_some()
            }),
        }
    }

    /// A list's rows, as indices into `rows`.
    fn list_rows(&self, panel: Panel) -> Vec<usize> {
        match panel {
            Panel::Projects => self.project_rows(),
            Panel::Agents => self.agent_rows(),
            _ => (0..self.rows.len()).collect(),
        }
    }

    /// The focused list's scroll, height, length, and the selection's place in it.
    fn active_position(&self) -> (usize, usize, usize, usize) {
        if self.focus == Focus::History {
            return (
                self.history_offset,
                self.history_height,
                self.history_rows.len(),
                self.history_selected,
            );
        }
        let panel = self.list_panel();
        let rows = self.list_rows(panel);
        let position = rows
            .iter()
            .position(|i| *i == self.selected)
            .unwrap_or_default();
        if panel == Panel::Projects {
            (
                self.projects_offset,
                self.projects_height,
                rows.len(),
                position,
            )
        } else {
            (self.offset, self.height, rows.len(), position)
        }
    }

    /// The most specific visible row containing the exact originating pane.
    fn origin_row(&self, session: &str, pane: &str) -> Option<usize> {
        let depth = |kind: Kind| match kind {
            Kind::Session => 0,
            Kind::Window => 1,
            Kind::Pane => 2,
        };
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                row.archive.is_none()
                    && row.members.iter().any(|i| {
                        self.panes
                            .get(*i)
                            .is_some_and(|p| p.session == session && p.id == pane)
                    })
            })
            .max_by_key(|(index, row)| (depth(row.kind), std::cmp::Reverse(*index)))
            .map(|(index, _)| index)
    }

    /// Whether a live agent is the Master, as the worker marks it.
    fn is_master(&self, agent: &vendetta_protocol::agent::Agent) -> bool {
        self.teams
            .key(agent)
            .is_some_and(|key| self.teams.masters.contains(key))
    }

    /// Whether a pane shows the Master.
    fn master_pane(&self, pane: &Pane) -> bool {
        pane.agents.iter().any(|agent| self.is_master(agent))
    }

    /// Whether a recorded conversation is the Master's.
    fn master_entry(&self, entry: &vendetta_protocol::history::Entry) -> bool {
        self.teams.masters.contains(&self.conversation(entry))
    }

    /// The header a pane is listed under: the Master's, else its project's.
    fn pane_group(&self, pane: &Pane) -> String {
        if self.master_pane(pane) {
            MASTER_GROUP.to_owned()
        } else {
            project_key(pane.project(), &self.panes)
        }
    }

    /// Where an exited conversation's archive is listed: as
    /// [`archive_location`] places it, under the Master's header when it is the
    /// Master's.
    fn archive_place(&self, entry: &vendetta_protocol::history::Entry) -> Option<(String, u32)> {
        let (session, index) = archive_location(entry, &self.panes, &self.server)?;
        Some(if self.master_entry(entry) {
            (MASTER_GROUP.to_owned(), index)
        } else if let Some((record, _)) = self.teams.entry_record(entry) {
            // Under its record's header, wherever its session was.
            (project_key(&record.record.name, &self.panes), index)
        } else {
            (session, index)
        })
    }
}

// Input and background work wake the UI independently of its preview frame timer.
struct UiWake(mpsc::SyncSender<()>);

impl std::task::Wake for UiWake {
    fn wake(self: std::sync::Arc<Self>) {
        let _ = self.0.try_send(());
    }
}

/// Puts each agent the worker listed into the tmux panes that show it, and
/// returns those outside every pane.
mod actions;
mod chat_panel;
mod chats;
mod draw;
mod event_loop;
mod format;
mod keys;
mod lifecycle;
mod order;
mod rebuild;
mod screen;
mod states;
mod switcher;
mod teams;

pub use event_loop::run;
pub(crate) use format::{Badge, LargeIcons, Shown, providers_of};
pub(crate) use lifecycle::{Folded, focus_window, live_key};
pub(crate) use screen::{Keyed, Screen, ScreenContext};
pub(crate) use teams::{remember, remember_value, remembered, remembered_value};

pub(in crate::ui) use format::{
    SANDBOX, STATES, clean, fit, process_label, provider_span, row_agents, sandbox_state,
    sandbox_typing, share_spans, states, summary, team_lead, team_trail, titles,
};
pub(in crate::ui) use keys::Flow;
#[cfg(test)]
pub(in crate::ui) use lifecycle::restored;
pub(in crate::ui) use lifecycle::{
    PREVIEW_REFIT, Restarted, StopTarget, archive_location, chooser_ancestor, deletes_in,
    deletion_done, deletion_request, live_unplaced, open_project, place_agents, planned,
    project_key, restore, resume_shared, sandbox_deletion, sandbox_entries_exited, target_name,
    topic_kind,
};
pub(in crate::ui) use rebuild::ENDED_ROW;
pub(in crate::ui) use teams::{
    Mark, MarkOutcome, TeamAgent, TeamOutcome, Teams, chooser_choices, file_actions,
};

#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod tests;
