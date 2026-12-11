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
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::{
    Request,
    deletions::{DeleteHistory, DeleteSelection},
    launch::ResumeAgent,
};
use vendetta_ui_common::team;

const FG: Color = Color::Rgb(205, 214, 244);
const MUTED: Color = Color::Rgb(127, 132, 156);
const BLUE: Color = Color::Rgb(137, 180, 250);
const GREEN: Color = Color::Rgb(166, 227, 161);
const YELLOW: Color = Color::Rgb(249, 226, 175);
const RED: Color = Color::Rgb(243, 139, 168);
/// An agent at its provider's usage limit.
const PEACH: Color = Color::Rgb(250, 179, 135);
/// A manager's mark: its agents are listed beneath it.
/// A provider's glyph in its colour, as the chooser draws it: the harness's
/// declared icon, or the generic agent icon for an id the worker did not list.
pub(crate) trait Badge {
    fn badge(&self, provider: &str) -> (String, Color);
}

impl Badge for IconSet {
    fn badge(&self, provider: &str) -> (String, Color) {
        let harness = crate::harnesses::get(provider);
        let (glyph, vendetta_ui_common::icons::Rgb(red, green, blue)) =
            self.harness(harness.as_ref());
        (glyph.to_owned(), Color::Rgb(red, green, blue))
    }
}

pub(crate) const MANAGER: Color = Color::Rgb(245, 194, 231);
/// A member tag: its manager's color, quieter than the Manager tag.
pub(crate) const MEMBER: Color = Color::Rgb(176, 140, 168);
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
use vendetta_protocol::rpc::projects::{CheckoutRef, HOST, ListedProject};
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

/// A listed agent's or entry's project id and checkout.
type Located = (String, Option<CheckoutRef>);

/// Who manages whom, as the worker lists its agents and their history.
#[derive(Clone, Debug, Default)]
struct Teams {
    /// Each live agent's conversation, by provider and PID.
    live: HashMap<(String, u32), String>,
    /// Conversations that manage a team.
    managers: HashSet<String>,
    /// Each member's managers, oldest first, by conversation.
    managed_by: HashMap<String, Vec<String>>,
    /// Each listed conversation's name: its title, else its provider.
    names: HashMap<String, String>,
    /// Conversations the owner or their manager muted.
    muted: HashSet<String>,
    /// Conversations the owner keeps from auto-delete.
    kept: HashSet<String>,
    /// Conversations deleted once idle.
    ephemeral: HashSet<String>,
    /// The Master's conversations, as the worker marks them.
    masters: HashSet<String>,
    /// Idle managers whose tree works, as `list_agents` marks them.
    team_working: HashSet<String>,
    /// When auto-delete deletes each exited conversation it will, by conversation.
    deletes: HashMap<String, i64>,
    /// When each live agent's status was last reported, while it reports no
    /// more, by conversation.
    stale: HashMap<String, i64>,
    /// When a Stop reached each live agent that has not exited since, by
    /// conversation.
    stopping: HashMap<String, i64>,
    /// The older harness build each live agent runs, while a launch starts a
    /// newer one, by conversation.
    builds: HashMap<String, vendetta_protocol::StaleBuild>,
    /// Project sandboxes' agents and conversations, by their handles.
    sandboxes: crate::sandboxes_ui::Sandboxes,
    /// Every sandbox project, agents or none, as `list_sandboxes` lists them.
    sandbox_projects: Vec<crate::sandboxes_ui::Project>,
    /// Conversations a project file declares, by conversation.
    declared: HashMap<String, crate::project_file_ui::Mark>,
    /// Every project file and its declared agents, as `project_files` lists them.
    files: Vec<crate::project_file_ui::File>,
    /// Why the last `project_files` did not read back.
    files_error: Option<String>,
    /// The project records, as `list_projects` lists them.
    projects: Vec<ListedProject>,
    /// Each record's index in `projects`, by id.
    project_ids: HashMap<String, usize>,
    /// This worker's checkouts, deepest first, with their record's index.
    host_checkouts: Vec<(String, usize)>,
    /// Each live agent's project id and checkout, by provider and PID; the
    /// wire's agent does not read them.
    agent_projects: HashMap<(String, u32), Located>,
    /// Each history entry's project id and checkout, by its agent key, as
    /// `agent_projects`.
    entry_projects: HashMap<(String, String, u32, String), Located>,
    /// Each live agent's checkout branch, by provider and PID, where it has one.
    agent_branches: HashMap<(String, u32), String>,
    /// This worker's name in its coordinator's fleet (`coordinator_status`);
    /// none off a coordinator, where a host's own agents name no place.
    own_worker: Option<String>,
}

impl Teams {
    /// Takes `list_projects`'s records and indexes them.
    fn set_projects(&mut self, projects: Vec<ListedProject>) {
        self.project_ids = projects
            .iter()
            .enumerate()
            .map(|(index, listed)| (listed.record.id.clone(), index))
            .collect();
        self.host_checkouts = projects
            .iter()
            .enumerate()
            .flat_map(|(index, listed)| {
                listed
                    .record
                    .checkouts
                    .iter()
                    .filter(|checkout| checkout.own_host())
                    .map(move |checkout| (checkout.path.clone(), index))
            })
            .collect();
        self.host_checkouts
            .sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        self.projects = projects;
    }

    /// The record with this id; an agent in no repository is in Chats,
    /// whatever session shows it.
    fn record(&self, id: &str) -> Option<&ListedProject> {
        self.projects.get(*self.project_ids.get(id)?)
    }

    /// The project id and checkout `list_agents` and `list_history` give each
    /// agent and entry, and each live agent's branch, read from their replies.
    fn read_projects(&mut self, agents: &[serde_json::Value], history: &[serde_json::Value]) {
        let read = |value: &serde_json::Value| {
            let id = value["project_id"].as_str().filter(|id| !id.is_empty())?;
            Some((
                id.to_owned(),
                serde_json::from_value(value["checkout"].clone()).ok(),
            ))
        };
        self.agent_projects = agents
            .iter()
            .filter_map(|value| {
                let key = (
                    value["provider"].as_str()?.to_owned(),
                    u32::try_from(value["pid"].as_u64()?).ok()?,
                );
                Some((key, read(value)?))
            })
            .collect();
        self.agent_branches = agents
            .iter()
            .filter_map(|value| {
                let branch = value["branch"]
                    .as_str()
                    .filter(|branch| !branch.is_empty())?;
                let key = (
                    value["provider"].as_str()?.to_owned(),
                    u32::try_from(value["pid"].as_u64()?).ok()?,
                );
                Some((key, branch.to_owned()))
            })
            .collect();
        self.entry_projects = history
            .iter()
            .filter_map(|value| {
                let entry: vendetta_protocol::history::Entry =
                    serde_json::from_value(value.clone()).ok()?;
                Some((entry.agent_key(), read(value)?))
            })
            .collect();
    }

    /// A live agent's record and checkout.
    fn agent_record(
        &self,
        agent: &vendetta_protocol::agent::Agent,
    ) -> Option<(&ListedProject, Option<CheckoutRef>)> {
        let (id, checkout) = self
            .agent_projects
            .get(&(agent.provider.to_string(), agent.pid))?;
        Some((self.record(id)?, checkout.clone()))
    }

    /// A live agent's checkout branch; empty when it has none.
    fn agent_branch(&self, agent: &vendetta_protocol::agent::Agent) -> &str {
        self.agent_branches
            .get(&(agent.provider.to_string(), agent.pid))
            .map_or("", String::as_str)
    }

    /// The record whose checkout on this worker holds `folder`, and that
    /// checkout, the deepest.
    fn record_at(&self, folder: &str) -> Option<(&ListedProject, CheckoutRef)> {
        let folder = folder.trim_end_matches('/');
        let (path, index) = self.host_checkouts.iter().find(|(path, _)| {
            folder == path
                || folder
                    .strip_prefix(path.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })?;
        Some((
            &self.projects[*index],
            CheckoutRef {
                place: HOST.into(),
                path: path.clone(),
            },
        ))
    }

    /// A history entry's record and checkout, as the worker listed them, else
    /// by its folder.
    fn entry_record(
        &self,
        entry: &vendetta_protocol::history::Entry,
    ) -> Option<(&ListedProject, Option<CheckoutRef>)> {
        if let Some((id, checkout)) = self.entry_projects.get(&entry.agent_key())
            && let Some(record) = self.record(id)
        {
            return Some((record, checkout.clone()));
        }
        self.record_at(&entry.cwd)
            .map(|(record, checkout)| (record, Some(checkout)))
    }
}

impl Teams {
    /// The sandbox project `name`, if it is one.
    fn sandbox_project(&self, name: &str) -> Option<&crate::sandboxes_ui::Project> {
        self.sandbox_projects
            .iter()
            .find(|project| project.name == name)
    }

    /// The places `list_agents` and `list_history` give each conversation.
    fn listed(agents: &[serde_json::Value], history: &[serde_json::Value]) -> Self {
        let mut teams = Self::default();
        for value in agents.iter().chain(history) {
            let Some(key) = value["conversation_key"]
                .as_str()
                .filter(|key| !key.is_empty())
            else {
                continue;
            };
            if value["manager"] == true {
                teams.managers.insert(key.to_owned());
            }
            if value["muted"] == true {
                teams.muted.insert(key.to_owned());
            }
            if value["kept"] == true {
                teams.kept.insert(key.to_owned());
            }
            if value["ephemeral"] == true {
                teams.ephemeral.insert(key.to_owned());
            }
            if value["master"] == true {
                teams.masters.insert(key.to_owned());
            }
            if value["team_working"] == true {
                teams.team_working.insert(key.to_owned());
            }
            if let Some(at) = value["deletes_ms"].as_i64() {
                teams.deletes.insert(key.to_owned(), at);
            }
            if let Some(at) = value["bridge_stale_ms"].as_i64() {
                teams.stale.insert(key.to_owned(), at);
            }
            if let Some(at) = value["stopping_ms"].as_i64() {
                teams.stopping.insert(key.to_owned(), at);
            }
            if let Ok(build) = serde_json::from_value(value["stale_build"].clone()) {
                teams.builds.insert(key.to_owned(), build);
            }
            let managers: Vec<String> = value["managers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|manager| manager.as_str())
                .filter(|manager| !manager.is_empty() && *manager != key)
                .map(str::to_owned)
                .collect();
            if !managers.is_empty() {
                teams.managed_by.entry(key.to_owned()).or_insert(managers);
            }
            if let Some(mark) = crate::project_file_ui::mark(value) {
                teams.declared.insert(key.to_owned(), mark);
            }
            // As the chooser names it: its title, else its tab, else its provider.
            let title = value["title"].as_str().unwrap_or_default();
            let name = if !title.trim().is_empty() {
                title
            } else if let Some(tab) = value["tab"].as_str().filter(|tab| !tab.is_empty()) {
                tab
            } else {
                &crate::harnesses::name(value["provider"].as_str().unwrap_or_default())
            };
            teams
                .names
                .entry(key.to_owned())
                .or_insert_with(|| clean(name));
        }
        for value in agents {
            if let (Some(provider), Some(pid), Some(key)) = (
                value["provider"]
                    .as_str()
                    .filter(|provider| !provider.is_empty()),
                value["pid"]
                    .as_u64()
                    .and_then(|pid| u32::try_from(pid).ok()),
                value["conversation_key"].as_str(),
            ) {
                teams
                    .live
                    .insert((provider.to_owned(), pid), key.to_owned());
            }
        }
        // A link on a loop, which the worker never makes, nests nowhere.
        let looping: Vec<(String, String)> = teams
            .managed_by
            .iter()
            .flat_map(|(key, managers)| managers.iter().map(move |m| (key.clone(), m.clone())))
            .filter(|(key, manager)| teams.under(manager, key))
            .collect();
        for (key, manager) in looping {
            if let Some(managers) = teams.managed_by.get_mut(&key) {
                managers.retain(|other| *other != manager);
                if managers.is_empty() {
                    teams.managed_by.remove(&key);
                }
            }
        }
        teams
    }

    /// Whether the conversation `key` is in `manager`'s team at any depth.
    fn under(&self, key: &str, manager: &str) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![key];
        while let Some(current) = stack.pop() {
            for above in self.managed_by.get(current).into_iter().flatten() {
                if above == manager {
                    return true;
                }
                if seen.insert(above.as_str()) {
                    stack.push(above);
                }
            }
        }
        false
    }

    /// The managers of the conversation `key`, oldest first.
    fn managers_of(&self, key: &str) -> &[String] {
        self.managed_by.get(key).map_or(&[], Vec::as_slice)
    }

    /// A live agent's conversation.
    fn key(&self, agent: &vendetta_protocol::agent::Agent) -> Option<&str> {
        self.live
            .get(&(agent.provider.to_string(), agent.pid))
            .map(String::as_str)
    }

    /// The managers of a live agent, oldest first; none in no team.
    fn agent_managers(&self, agent: &vendetta_protocol::agent::Agent) -> &[String] {
        self.key(agent).map_or(&[], |key| self.managers_of(key))
    }

    /// What the chooser shows of a live agent's state.
    fn shown(&self, agent: &vendetta_protocol::agent::Agent) -> Shown {
        self.shown_of(self.key(agent), agent.state)
    }

    /// What the chooser shows of the conversation `key` in `state`: Team
    /// working for an idle manager whose tree works, else its own state.
    fn shown_of(&self, key: Option<&str>, state: State) -> Shown {
        Shown::of(
            state,
            key.is_some_and(|key| self.team_working.contains(key)),
        )
    }

    fn manages(&self, agent: &vendetta_protocol::agent::Agent) -> bool {
        self.key(agent)
            .is_some_and(|key| self.managers.contains(key))
    }

    /// A conversation's name, for confirmations.
    fn name(&self, key: &str) -> String {
        self.names
            .get(key)
            .cloned()
            .unwrap_or_else(|| "an agent no longer listed".into())
    }

    /// The listed names of these managers, shortened as tags show them.
    fn manager_names<'a>(&self, managers: impl IntoIterator<Item = &'a String>) -> Vec<String> {
        managers
            .into_iter()
            .filter_map(|manager| team::manager_name(self.names.get(manager)?))
            .collect()
    }

    /// The member tag of the conversation `key`: `↳` and its managers'
    /// names, none when it is in no team or none of them is listed.
    fn member_tag(&self, key: &str) -> Option<String> {
        team::managers_tag(&self.manager_names(self.managers_of(key)))
    }

    /// The mark of `key` drawn beneath `manager`: its other managers.
    fn others_tag(&self, key: &str, manager: &str) -> Option<String> {
        team::others_tag(
            &self.manager_names(self.managers_of(key).iter().filter(|m| *m != manager)),
        )
    }

    /// How many members a manager's team has.
    fn members(&self, manager: &str) -> usize {
        self.managed_by
            .values()
            .filter(|managers| managers.iter().any(|key| key == manager))
            .count()
    }
}

/// An agent a team action names: its conversation, and what the chooser
/// knows of it to refuse what the worker would.
#[derive(Clone, Debug)]
struct TeamAgent {
    key: String,
    name: String,
    project: String,
    cwd: String,
    provider: String,
    master: bool,
    manager: bool,
    /// Its managers, oldest first.
    managers: Vec<String>,
}

/// A team change's outcome: what happened and a warning, or why not.
type TeamOutcome = Result<(String, Option<String>), String>;

fn project_key(project: &str, panes: &[Pane]) -> String {
    panes
        .iter()
        .find(|pane| pane.session_name == project)
        .map(|pane| format!("{:?}/{}", pane.server, pane.session))
        .unwrap_or_else(|| format!("archive-{project}"))
}

// The same unfiltered projection defines both displayed archive parents and
// parent-selection deletion scope. Topic lookup still uses exact identities.
/// The chooser's remembered choices, beside its other state.
fn chooser_state() -> std::path::PathBuf {
    vendetta_protocol::state_directory().join("chooser.json")
}

/// The chooser's remembered choices.
fn chooser_choices() -> serde_json::Value {
    std::fs::read(chooser_state())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

/// A choice as the chooser last remembered it.
pub(crate) fn remembered(name: &str) -> Option<bool> {
    chooser_choices()[name].as_bool()
}

/// Remembers a choice beside the others. Best effort: an unsaved choice
/// still applies while the chooser is open.
pub(crate) fn remember(name: &str, value: bool) {
    remember_value(name, serde_json::json!(value));
}

/// A remembered choice of any shape; `null` when none is.
pub(crate) fn remembered_value(name: &str) -> serde_json::Value {
    chooser_choices()[name].clone()
}

/// Remembers any choice beside the others, as `remember` does.
pub(crate) fn remember_value(name: &str, value: serde_json::Value) {
    let path = chooser_state();
    let temporary = path.with_extension(format!("json.{}", std::process::id()));
    let mut choices = chooser_choices();
    choices[name] = value;
    let saved = vendetta_protocol::private_state_directory(&vendetta_protocol::state_directory())
        .and_then(|()| {
            std::fs::write(&temporary, choices.to_string())?;
            std::fs::rename(&temporary, &path)?;
            Ok(())
        });
    if saved.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// What the trust key does about a file: trust it, approve what it added, or
/// stop trusting it; nothing for one that does not check in an untrusted folder.
fn file_actions(file: &crate::project_file_ui::File) -> Option<&'static str> {
    Some(match file.state {
        // One that does not check is never trusted; its trusted folder can
        // be untrusted.
        _ if file.error.is_some() && !file.trusted => return None,
        "untrusted" => "trust project file",
        _ if !file.pending.is_empty() => "approve",
        _ => "untrust project file",
    })
}

/// How long the preview waits before asking again to fit a pane.
const PREVIEW_REFIT: Duration = Duration::from_secs(3);

/// Each history entry with whether it exited: as the worker says, or, for a
/// sandbox's, once its process is no longer among the listed agents, which the
/// sandbox's history may say a few seconds later.
fn sandbox_entries_exited<'a>(
    recorded: &'a [serde_json::Value],
    listed: &'a [serde_json::Value],
) -> impl Iterator<Item = (&'a serde_json::Value, bool)> {
    recorded.iter().map(move |value| {
        let gone = value["sandbox"].is_object()
            && !listed
                .iter()
                .any(|agent| agent["process_key"] == value["process_key"]);
        (value, value["exited"] == true || gone)
    })
}

/// Whether a history entry is a live agent in no host pane: one outside tmux,
/// or a sandbox's, whose `server` names its sandbox.
fn live_unplaced(entry: &vendetta_protocol::history::Entry) -> bool {
    !entry.exited && (entry.server.is_empty() || crate::sandboxes_ui::is_handle(entry.pid))
}

fn archive_location(
    entry: &vendetta_protocol::history::Entry,
    panes: &[Pane],
    server: &str,
) -> Option<(String, u32)> {
    // A sandbox conversation is never at a host tab: history lists it.
    if !entry.exited
        || crate::sandboxes_ui::is_handle(entry.pid)
        || entry.project.is_empty()
        || (!entry.server.is_empty()
            && !vendetta_protocol::pane::same_server(&entry.server, server))
    {
        return None;
    }
    let index = entry.tab.split_once(':')?.0.parse::<u32>().ok()?;
    let project_panes = panes.iter().filter(|pane| pane.project() == entry.project);
    if !entry.managed
        && project_panes.clone().any(|pane| {
            pane.managed_project.is_none()
                && pane.window_index == index
                && !pane.dead
                && (!pane.agents.is_empty() || !crate::terminal::is_shell(&pane.command))
        })
    {
        return None;
    }
    Some((project_key(&entry.project, panes), index))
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
    },
    Stop(Vec<StopTarget>),
    /// Confirming a restart of one agent; `force` once the worker refused it
    /// as busy.
    Restart {
        target: StopTarget,
        force: bool,
    },
    /// Confirming that `manager` manages the tagged `members`.
    Absorb {
        manager: TeamAgent,
        members: Vec<TeamAgent>,
    },
    /// Confirming that these agents leave their teams, and managers' teams dissolve.
    Release(Vec<TeamAgent>),
    /// Confirming the deletion of another worker's agent, which that worker
    /// carries out (`delete_agent`).
    DeleteElsewhere(Vec<TeamAgent>),
    /// Confirming a decision about a project's `vendetta.toml`.
    ProjectFile(crate::project_file_ui::Confirm),
    /// What a project's `vendetta.toml` declares and where it stands, by folder.
    FileInfo(String),
}

/// A live agent to stop, pinned by PID and process start.
#[derive(Clone)]
struct StopTarget {
    provider: String,
    pid: u32,
    start: String,
    /// A sandbox agent's wrapped process key: the worker pins it, not `/proc` here.
    process_key: Option<String>,
    title: String,
    project: String,
    state: State,
    /// When a Stop reached it, while it has not exited: past
    /// `FORCE_STOP_AFTER_MS`, confirming force stops it (`kill_agent`).
    stopping_ms: Option<i64>,
}

/// A target's name for a notice: its title, else its provider.
fn target_name(target: &StopTarget) -> String {
    if target.title.is_empty() {
        crate::harnesses::name(&target.provider)
    } else {
        clean(&target.title)
    }
}

/// What a restart came to.
enum Restarted {
    /// It resumed, as the notice says.
    Done(String),
    /// Refused as busy: confirming again forces it.
    Busy(StopTarget),
    /// Refused or failed, and why.
    Failed(String),
}

/// How a confirmation names a planned topic: by its platform's word for it.
fn topic_kind(deletion: &Deletion, topic: &vendetta_protocol::TopicRef) -> &'static str {
    match deletion.place(topic).map(|place| place.platform.as_str()) {
        Some("telegram") => "Telegram topic",
        Some("discord") => "Discord channel",
        Some("app") => "app chat",
        _ => "topic",
    }
}

/// What a carried-out deletion did, and the topics and chats the plugin
/// serving them has yet to delete.
fn deletion_done(deletion: &Deletion) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut parts = Vec::new();
    if !deletion.targets.is_empty() {
        parts.push(format!(
            "Closed {}",
            count(deletion.targets.len(), "terminal", "terminals")
        ));
    }
    if !deletion.entries.is_empty() {
        parts.push(format!(
            "{} {}",
            if parts.is_empty() {
                "Deleted"
            } else {
                "deleted"
            },
            count(deletion.entries.len(), "conversation", "conversations")
        ));
    }
    let mut done = parts.join(" and ");
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for topic in deletion.entries.iter().flat_map(|(_, topics)| topics) {
        let kind = topic_kind(deletion, topic);
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, n)) => *n += 1,
            None => kinds.push((kind, 1)),
        }
    }
    if !kinds.is_empty() {
        let kinds: Vec<String> = kinds
            .into_iter()
            .map(|(kind, n)| count(n, kind, &format!("{kind}s")))
            .collect();
        done += &format!(
            "; the plugin serving them has yet to delete {}",
            kinds.join(" and ")
        );
    }
    done
}

/// The Manager tag before a conversation's name in a confirmation, if it manages.
fn team_lead(teams: &Teams, key: &str) -> Option<Span<'static>> {
    teams.managers.contains(key).then(|| {
        Span::styled(
            format!("{} ", team::MANAGER_TAG),
            Style::default().fg(MANAGER).bold(),
        )
    })
}

/// The member tag after a conversation's name in a confirmation, which
/// lists every agent on its own.
fn team_trail(teams: &Teams, key: &str) -> Option<Span<'static>> {
    teams
        .member_tag(key)
        .map(|tag| Span::styled(format!(" {tag}"), Style::default().fg(MEMBER)))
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
    /// A restart's outcome arrives here.
    restarting: Option<mpsc::Receiver<Restarted>>,
    /// Who manages whom, as the worker lists it.
    teams: Teams,
    /// A team change's outcome arrives here.
    team_change: Option<mpsc::Receiver<TeamOutcome>>,
    /// A mute's outcome arrives here.
    muting: Option<mpsc::Receiver<MarkOutcome>>,
    /// A keep's outcome arrives here.
    keeping: Option<mpsc::Receiver<MarkOutcome>>,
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
    people_screen: Option<crate::people_ui::Screen>,
    overview: Option<crate::pages_ui::Screen>,
    /// The Chats view, kept once opened so its link stays up.
    pub(crate) chats: Option<crate::chat::ChatView>,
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
    /// A New agent from the Chats view: its chat opens once it is listed.
    chats_launch: bool,
    launch_dialog: Option<crate::launch_ui::Dialog>,
    /// Enter asked for the launch dialog: on a sandbox project with
    /// nothing here to open.
    new_agent_wanted: bool,
    /// A manager's "Team model & effort".
    team_dialog: Option<crate::launch_ui::TeamDialog>,
    session_dialog: Option<crate::session_ui::Dialog>,
    /// The selected project's editor: its name, colour, and default place.
    project_dialog: Option<crate::project_ui::Dialog>,
    launched_target: Option<TerminalRef>,
    // The project the chooser was opened from keeps its header even without agents.
    origin_project: Option<String>,
    server: String,
    history: Vec<vendetta_protocol::history::Entry>,
    deleted_history: HashSet<(String, String, u32, String)>,
    history_rows: Vec<usize>,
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
    /// Each project file's row the owner opened or folded, by folder; the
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

/// The agents a row stands for: those in its panes, then those outside tmux.
fn row_agents<'a>(
    row: &'a Row,
    panes: &'a [Pane],
    unplaced: &'a [Agent],
) -> impl Iterator<Item = &'a vendetta_protocol::agent::Agent> + 'a {
    row.members
        .iter()
        .flat_map(|i| panes[*i].agents.iter())
        .chain(row.agents.iter().map(|i| &unplaced[*i]))
}

fn states<'a>(
    row: &'a Row,
    panes: &'a [Pane],
    unplaced: &'a [Agent],
) -> impl Iterator<Item = State> + 'a {
    row_agents(row, panes, unplaced).map(|a| a.state)
}

/// What the chooser shows of an agent's state: its own, or Team working for
/// an idle manager with an agent beneath it still working.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Approval,
    Input,
    Running,
    TeamWorking,
    Limited,
    Idle,
    Unknown,
}

impl Shown {
    pub(crate) fn of(state: State, team_working: bool) -> Self {
        match state {
            State::Idle if team_working => Self::TeamWorking,
            State::Approval => Self::Approval,
            State::Input => Self::Input,
            State::Running => Self::Running,
            State::Limited => Self::Limited,
            State::Idle => Self::Idle,
            State::Unknown => Self::Unknown,
        }
    }

    /// Its icon: the team glyph for Team working.
    pub(crate) fn icon(self, icons: &IconSet) -> &'static str {
        match self {
            Self::Approval => icons.state(State::Approval),
            Self::Input => icons.state(State::Input),
            Self::Running => icons.state(State::Running),
            Self::TeamWorking => icons.get(Icon::Manager),
            Self::Limited => icons.state(State::Limited),
            Self::Idle => icons.state(State::Idle),
            Self::Unknown => icons.state(State::Unknown),
        }
    }

    /// Its colour, as the HUD colours states; Team working in the running one.
    pub(crate) fn color(self) -> Color {
        match self {
            Self::Running | Self::TeamWorking => GREEN,
            Self::Input => YELLOW,
            Self::Approval => RED,
            Self::Limited => PEACH,
            Self::Idle => BLUE,
            Self::Unknown => MUTED,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Approval => State::Approval.label(),
            Self::Input => State::Input.label(),
            Self::Running => State::Running.label(),
            Self::TeamWorking => "TEAM WORKING",
            Self::Limited => State::Limited.label(),
            Self::Idle => State::Idle.label(),
            Self::Unknown => State::Unknown.label(),
        }
    }
}

/// The states a project's counts list, most urgent first.
const STATES: [Shown; 7] = [
    Shown::Approval,
    Shown::Input,
    Shown::Running,
    Shown::TeamWorking,
    Shown::Limited,
    Shown::Idle,
    Shown::Unknown,
];

/// Large provider icons drawn through Kitty graphics, by provider id.
pub(crate) type LargeIcons = HashMap<String, LargeIcon>;

fn provider_span(provider: &str, icons: &IconSet, large: &LargeIcons) -> Span<'static> {
    large.get(provider).map(LargeIcon::span).unwrap_or_else(|| {
        let (badge, color) = icons.badge(provider);
        Span::styled(format!("{badge} "), color)
    })
}

/// The providers of `agents`, each once: the worker's harnesses in its order,
/// then any it did not list, as they come.
pub(crate) fn providers_of<'a>(agents: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut present: Vec<String> = Vec::new();
    for provider in agents {
        if !present.iter().any(|known| known == provider) {
            present.push(provider.to_owned());
        }
    }
    let listed = crate::harnesses::ids();
    let (known, unknown): (Vec<String>, Vec<String>) =
        present.into_iter().partition(|id| listed.contains(id));
    let mut ordered: Vec<String> = listed.into_iter().filter(|id| known.contains(id)).collect();
    ordered.extend(unknown);
    ordered
}

/// How a confirmation names a process: by PID, or a sandbox agent by its
/// sandbox, since the chooser's handle for it is no PID.
fn process_label(pid: u32, process_key: Option<&str>) -> String {
    if !crate::sandboxes_ui::is_handle(pid) {
        return format!("PID {pid}");
    }
    match process_key.and_then(crate::sandboxes_ui::sandbox_of) {
        Some((name, None)) => format!("in sandbox {name}"),
        Some((name, Some(person))) => format!("in {person}'s sandbox {name}"),
        None => "in a sandbox".into(),
    }
}

/// Why the preview's terminal key does nothing on a sandbox agent.
fn sandbox_typing(keys: &crate::keys::Keys) -> String {
    format!(
        "Typing in the preview is not in sandboxes yet; {} opens the agent.",
        keys.label(Action::Confirm)
    )
}

/// A sandbox's badge.
const SANDBOX: Color = Color::Rgb(137, 220, 235);

/// The icon a sandbox agent shows in place of its state while its sandbox
/// cannot be reached: stopped, or unreachable (its link or runtime down).
fn sandbox_state(sandbox: &crate::sandboxes_ui::SandboxAgent) -> Option<Icon> {
    match sandbox.state {
        vendetta_protocol::SandboxState::Running => None,
        vendetta_protocol::SandboxState::Stopped | vendetta_protocol::SandboxState::Updating => {
            Some(Icon::Stopped)
        }
        vendetta_protocol::SandboxState::Unreachable
        | vendetta_protocol::SandboxState::Unavailable => Some(Icon::Unreachable),
    }
}

/// A share's marks.
const SHARED: Color = Color::Rgb(245, 194, 231);

/// The share marks of what `sandboxes` lists: `⇄` when another person shares
/// any of it, and the given-share glyph with how many people see it.
fn share_spans<'a>(
    sandboxes: impl IntoIterator<Item = &'a crate::sandboxes_ui::SandboxAgent>,
    icons: &IconSet,
) -> Vec<Span<'static>> {
    let (mut received, mut people) = (false, std::collections::BTreeSet::new());
    for sandbox in sandboxes {
        received |= sandbox.shared.is_some();
        people.extend(sandbox.shares.iter().cloned());
    }
    let mut spans = Vec::new();
    if received {
        spans.push(Span::styled(
            format!("{} ", icons.get(Icon::Received)),
            SHARED,
        ));
    }
    if !people.is_empty() {
        spans.push(Span::styled(
            format!("{}{} ", icons.get(Icon::Given), people.len()),
            SHARED,
        ));
    }
    spans
}

/// An agent's state icon, dimmed to its sandbox's state when that is down.
fn state_span(
    agent: &vendetta_protocol::agent::Agent,
    icons: &IconSet,
    teams: &Teams,
    count: &str,
) -> Span<'static> {
    match teams.sandboxes.get(&agent.pid).and_then(sandbox_state) {
        Some(icon) => Span::styled(format!("{}{count} ", icons.get(icon)), MUTED),
        None => {
            let shown = teams.shown(agent);
            Span::styled(format!("{}{count} ", shown.icon(icons)), shown.color())
        }
    }
}

fn summary(
    row: &Row,
    panes: &[Pane],
    unplaced: &[Agent],
    teams: &Teams,
    icons: &IconSet,
    large: &LargeIcons,
) -> Line<'static> {
    let sandboxes = &teams.sandboxes;
    let sandbox_badge = row
        .agents
        .iter()
        .any(|i| sandboxes.contains_key(&unplaced[*i].pid))
        .then(|| Span::styled(format!("{} ", icons.get(Icon::Sandbox)), SANDBOX));
    let shares = share_spans(
        row.agents
            .iter()
            .filter_map(|i| sandboxes.get(&unplaced[*i].pid)),
        icons,
    );
    if row.kind == Kind::Session {
        // Members follow tab/pane order. Keep multiple agents in a pane stable
        // across process-table refreshes instead of grouping by provider/state.
        let mut spans = Vec::new();
        for &index in &row.members {
            let mut agents: Vec<_> = panes[index].agents.iter().collect();
            agents.sort_by_key(|agent| agent.pid);
            spans.extend(agents.into_iter().map(|agent| {
                let shown = teams.shown(agent);
                Span::styled(format!("{} ", shown.icon(icons)), shown.color())
            }));
        }
        spans.extend(
            row.agents
                .iter()
                .map(|i| state_span(&unplaced[*i], icons, teams, "")),
        );
        // The project runs agents in its sandbox; one that is not running says so.
        let container = (row.key != MASTER_GROUP)
            .then(|| teams.sandbox_project(&row.label))
            .flatten();
        spans.extend(sandbox_badge.or_else(|| {
            container.map(|_| Span::styled(format!("{} ", icons.get(Icon::Sandbox)), SANDBOX))
        }));
        if let Some(state) = container.and_then(|project| project.state_label()) {
            spans.push(Span::styled(format!("{state} "), MUTED));
        }
        spans.extend(shares);
        return Line::from(spans);
    }
    let mut spans = Vec::new();
    let providers = providers_of(row_agents(row, panes, unplaced).map(|a| a.provider.as_str()));
    for provider in &providers {
        let agents: Vec<_> = row_agents(row, panes, unplaced)
            .filter(|a| a.provider.as_str() == provider)
            .collect();
        spans.push(provider_span(provider, icons, large));
        spans.extend(sandbox_badge.clone());
        spans.extend(shares.iter().cloned());
        // A sandbox agent whose sandbox is down shows that, not its last state.
        let (down, agents): (Vec<_>, Vec<_>) = agents
            .into_iter()
            .partition(|a| sandboxes.get(&a.pid).and_then(sandbox_state).is_some());
        spans.extend(down.iter().map(|agent| state_span(agent, icons, teams, "")));
        for state in STATES {
            let count = agents.iter().filter(|a| teams.shown(a) == state).count();
            if count == 0 {
                continue;
            }
            let count = if count > 1 {
                format!(" {count}")
            } else {
                String::new()
            };
            spans.push(Span::styled(
                format!("{}{count} ", state.icon(icons)),
                state.color(),
            ));
        }
    }
    Line::from(spans)
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}

fn titles<'a>(agents: impl Iterator<Item = &'a vendetta_protocol::agent::Agent>) -> String {
    let mut seen = HashSet::new();
    agents
        .map(|a| a.title.as_str())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `text` in `columns`, ending in an ellipsis when cut.
fn fit(text: &str, columns: u16) -> String {
    crate::dialog::head(text, usize::from(columns))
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
            restarting: None,
            teams: Teams::default(),
            team_change: None,
            muting: None,
            keeping: None,
            notice: String::new(),
            warning: String::new(),
            worker_error: None,
            worker_outdated: false,
            hub: crate::tasks_ui::Hub::Off,
            hub_refresh: None,
            tasks_screen: None,
            people_screen: None,
            overview: None,
            chats: None,
            chats_shown: false,
            chat_panel: config.preview.show == crate::config::PreviewShow::Chat,
            chat_typing: false,
            chat_panel_key: None,
            chat_place: None,
            chats_launch: false,
            launch_dialog: None,
            new_agent_wanted: false,
            team_dialog: None,
            session_dialog: None,
            project_dialog: None,
            launched_target: None,
            origin_project: None,
            server: String::new(),
            history: vec![],
            deleted_history: HashSet::new(),
            history_rows: vec![],
            history_listed: false,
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

    fn remove_history(&mut self, entry: &vendetta_protocol::history::Entry) {
        let key = entry.agent_key();
        self.deleted_history.insert(key.clone());
        self.history.retain(|entry| entry.agent_key() != key);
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
    /// `(short, full)`, as `arch/home` and `arch · sandbox home`; none for a
    /// host's own agent off a coordinator.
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
            None => vendetta_protocol::agent::project(&agent.cwd),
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
            Action::Close | Action::CloseTagged | Action::Stop | Action::Restart => format!(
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

    fn open_selected(&mut self, terminals: &Terminals) -> Option<TerminalRef> {
        // A project opens into its agents; one with none opens its session.
        if self.opens_agents() {
            self.enter_agents();
            return None;
        }
        if let Some(refusal) = self.share_refusal(Action::Confirm) {
            self.error = refusal;
            return None;
        }
        // A sandbox project has no session here to open until an agent
        // starts in its sandbox: Enter starts one.
        if self.opens_new_agent() {
            self.new_agent_wanted = true;
            return None;
        }
        // A collaborator resumes a shared conversation in its sharer's sandbox.
        if let Some(entry) = self.selected_entry().filter(|entry| entry.exited)
            && let Some(shared) = self.sandbox(entry.pid).and_then(|m| m.shared.clone())
        {
            if let Err(error) = resume_shared(terminals.socket(), entry) {
                self.error = crate::sandboxes_ui::refusal(&format!("{error:#}")).to_owned();
                return None;
            }
            self.notice = format!(
                "Resumed in {}'s sandbox; it is listed here once it starts.",
                clean(&shared.by)
            );
            return None;
        }
        let hostless = match self.focus {
            Focus::Tree => self
                .rows
                .get(self.selected)
                .and_then(Row::hostless)
                .map(|index| self.unplaced[index].pid),
            Focus::History => self
                .selected_history()
                .filter(|entry| live_unplaced(entry))
                .map(|entry| entry.pid),
        };
        if let Some(worker) = hostless
            .and_then(|pid| self.sandbox(pid))
            .and_then(|sandbox| sandbox.worker.clone())
        {
            self.error = format!("This agent runs on {}", clean(&worker));
            return None;
        }
        if let Some(sandbox) = hostless.and_then(|pid| self.sandbox(pid)) {
            // The worker selects it inside its sandbox; tmux shows the attach pane.
            match crate::sandboxes_ui::focus(terminals.socket(), &self.server, &sandbox.process_key)
            {
                Ok(target) => return Some(target),
                Err(error) => self.error = format!("{error:#}"),
            }
            return None;
        }
        if let Some(pid) = hostless {
            match crate::ui::focus_window(pid) {
                Ok(()) => self.close = true,
                Err(error) => {
                    self.error = format!("This agent runs outside tmux. {error:#}");
                }
            }
            return None;
        }
        if self.focus == Focus::Tree
            && let Some(folder) = self.rows.get(self.selected).and_then(|row| {
                row.key
                    .strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX)
            })
        {
            self.help_scroll = 0;
            self.mode = Mode::FileInfo(folder.to_owned());
            return None;
        }
        if self.focus == Focus::Tree
            && let Some(row) = self
                .rows
                .get(self.selected)
                .filter(|row| row.key.ends_with(PAST_SCHEDULES))
        {
            let key = row.key.clone();
            let expanded = self.is_expanded(&key);
            self.expanded.insert(key, !expanded);
            self.rebuild();
            return None;
        }
        if self.focus == Focus::Tree
            && self.rows.get(self.selected).is_some_and(|row| {
                row.key.starts_with("cron:")
                    || (row.kind == Kind::Session
                        && row.pane.is_none()
                        && !self
                            .history
                            .iter()
                            .any(|entry| entry.exited && entry.project == row.label)
                        && self
                            .schedules
                            .iter()
                            .any(|r| r.schedule.tmux_session == row.label))
            })
        {
            self.open_schedules(terminals.socket());
            return None;
        }
        // A declared agent not running yet starts through its file.
        if self.focus == Focus::Tree && self.start_declared(terminals.socket()) {
            return None;
        }
        let result = if let Some(entry) = self.selected_entry().filter(|entry| entry.exited) {
            restore(terminals.socket(), &self.server, entry)
        } else if self.focus == Focus::Tree
            && let Some(row) = self
                .rows
                .get(self.selected)
                .filter(|row| row.kind == Kind::Session)
        {
            if let Some(target) = row.target(&self.panes) {
                return Some(target);
            }
            let entry = self
                .history
                .iter()
                .find(|entry| entry.project == row.label)
                .cloned()
                .or_else(|| {
                    let pane = self.panes.get(row.pane?)?;
                    Some(vendetta_protocol::history::Entry {
                        project: row.label.clone(),
                        cwd: pane.cwd.clone(),
                        boot: vendetta_ui_common::process::boot_id().to_owned(),
                        server: self.server.clone(),
                        managed: false,
                        pane: String::new(),
                        tmux_session: String::new(),
                        provider: String::new(),
                        pid: 0,
                        process_start: String::new(),
                        session_id: String::new(),
                        session_file: String::new(),
                        session_profile_id: None,
                        exited: true,
                        state: State::Unknown,
                        activity: None,
                        detail: String::new(),
                        updated_ms: 0,
                        title: String::new(),
                        tab: String::new(),
                        background: Vec::new(),
                    })
                })?;
            open_project(terminals.socket(), entry)
        } else {
            return self.selected_target();
        };
        match result {
            Ok(target) => Some(target),
            Err(error) => {
                self.error = error.to_string();
                None
            }
        }
    }

    /// The tree's close for an ended conversation the overview names: its
    /// deletion from the history, confirmed as there. Nothing else acts on
    /// an ended conversation.
    fn overview_ended(
        &mut self,
        action: Action,
        found: Option<vendetta_protocol::history::Entry>,
        socket: &std::path::Path,
    ) {
        if action != Action::Close {
            self.error = format!(
                "That conversation has ended; {} restores it.",
                self.config.keys.label(Action::Confirm)
            );
            return;
        }
        let Some(found) = found else {
            self.error = "That conversation is no longer in the history.".into();
            return;
        };
        if let Some(shared) = self.sandbox(found.pid).and_then(|m| m.shared.as_ref()) {
            self.error = format!(
                "{} stops and deletes their own agents; you can leave the share in the apps.",
                clean(&shared.by)
            );
            return;
        }
        if self.on_another_worker(found.pid) {
            return self.delete_elsewhere_mode(vec![self.entry_agent(&found)]);
        }
        if self.sandbox(found.pid).is_some() {
            return self.delete_sandbox_conversation(&found, socket);
        }
        match planned(
            &self.server,
            Vec::new(),
            &self.panes,
            vec![found],
            Vec::new(),
        ) {
            Ok(deletion) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    sandbox_plan: None,
                };
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// Asks to delete an exited sandbox conversation as the worker plans it:
    /// its entry in the sandbox, with the topics and chats bound to it here.
    fn delete_sandbox_conversation(
        &mut self,
        entry: &vendetta_protocol::history::Entry,
        socket: &std::path::Path,
    ) {
        let Some(sandbox) = self.sandbox(entry.pid) else {
            return;
        };
        let planned = crate::sandboxes_ui::plan_deletion(socket, &sandbox.process_key)
            .and_then(|planned| sandbox_deletion(&planned, entry));
        match planned {
            Ok((deletion, plan)) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    sandbox_plan: Some(plan),
                };
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    /// The tree's stop, close, rename, or schedule for the overview's
    /// selected agent, selected in the tree and confirmed over the overview;
    /// an ended conversation's close deletes it from the history, as there.
    fn overview_action(
        &mut self,
        action: Action,
        entry: crate::pages_ui::Entry,
        socket: &std::path::Path,
    ) {
        let crate::pages_ui::Entry::Agent {
            pid,
            provider,
            pane,
            exited,
        } = entry
        else {
            return;
        };
        if exited {
            let found = self
                .history
                .iter()
                .find(|entry| entry.pid == pid && entry.provider == provider && entry.exited)
                .cloned();
            return self.overview_ended(action, found, socket);
        }
        let placed = self.panes.iter().position(|candidate| {
            candidate.id == pane && candidate.agents.iter().any(|agent| agent.pid == pid)
        });
        let selected = match placed {
            Some(index) => self.reveal(index),
            None => match self
                .unplaced
                .iter()
                .position(|found| found.pid == pid)
                .and_then(|index| self.rows.iter().position(|row| row.agents.contains(&index)))
            {
                Some(row) => {
                    self.selected = row;
                    self.keep_visible();
                    true
                }
                None => false,
            },
        };
        if !selected {
            self.error = "That agent is gone or hidden by the chooser's filters.".into();
            return;
        }
        self.focus = Focus::Tree;
        if let Some(refusal) = self.share_refusal(action) {
            self.error = refusal;
            return;
        }
        match action {
            Action::Close
                if placed.is_none()
                    && self
                        .rows
                        .get(self.selected)
                        .is_some_and(|row| self.row_elsewhere(row)) =>
            {
                let agents = self
                    .rows
                    .get(self.selected)
                    .map(|row| self.elsewhere_agents(row))
                    .unwrap_or_default();
                self.delete_elsewhere_mode(agents);
            }
            Action::Close if placed.is_none() => {
                self.error = format!(
                    "It runs outside tmux, with no terminal here to close; {} stops it.",
                    self.config.keys.label(Action::Stop)
                );
            }
            Action::Close => self.kill_mode(false),
            Action::Stop => {
                // Only this agent, whatever rows are tagged.
                let tags = std::mem::take(&mut self.tags);
                self.stop_mode();
                self.tags = tags;
            }
            Action::Schedule => self.open_schedules(socket),
            // Only this agent, whatever rows are tagged.
            Action::Mute => self.toggle_mark(Mark::Mute, socket, false),
            Action::Keep => self.toggle_mark(Mark::Keep, socket, false),
            // The agent's own name, which every app shows.
            Action::Rename => match self.name_subject() {
                Some((key, input)) => self.mode = Mode::Name { key, input },
                None => {
                    self.error =
                        "Its pane shows more than one agent; rename it from the tree.".into()
                }
            },
            _ => {}
        }
    }

    /// Selects an ended conversation's history row, where the confirm key
    /// restores it, as the tree restores any.
    fn offer_restore(&mut self, row: Option<usize>) {
        match row {
            Some(row) => {
                self.focus = Focus::History;
                self.history_selected = row;
                self.keep_visible();
                // Named, since the history panel may be hidden.
                let label = self
                    .selected_history()
                    .map(|entry| self.history_label(entry, true))
                    .unwrap_or_default();
                self.notice = format!(
                    "{} restores {label}.",
                    self.config.keys.label(Action::Confirm)
                );
            }
            None => {
                self.error =
                    "That conversation is not visible in the activity history; clear the filters."
                        .into()
            }
        }
    }

    /// Opens what an overview entry names: an agent's pane, an ended
    /// conversation in the history, a schedule, or a task.
    fn open_overview(
        &mut self,
        entry: crate::pages_ui::Entry,
        terminals: &Terminals,
    ) -> Option<TerminalRef> {
        use crate::pages_ui::Entry;
        match entry {
            Entry::Agent {
                pid,
                provider,
                pane,
                exited,
            } => {
                self.overview = None;
                if !exited
                    && let Some(index) = self.panes.iter().position(|candidate| {
                        candidate.id == pane && candidate.agents.iter().any(|a| a.pid == pid)
                    })
                {
                    self.focus = Focus::Tree;
                    if self.reveal(index) {
                        return self.open_selected(terminals);
                    }
                }
                // Asked for by name, an ended conversation shows while this
                // chooser is open, though exited ones are hidden.
                if exited && self.hide_exited {
                    self.hide_exited = false;
                    self.rebuild();
                }
                let row = self.history_rows.iter().position(|index| {
                    let entry = &self.history[*index];
                    entry.pid == pid && entry.provider == provider && entry.exited == exited
                });
                if !exited && let Some(row) = row {
                    self.focus = Focus::History;
                    self.history_selected = row;
                    self.keep_visible();
                    return self.open_selected(terminals);
                }
                self.offer_restore(row);
                None
            }
            Entry::Schedule(id) => {
                match self
                    .schedules
                    .iter()
                    .find(|record| record.schedule.id == id)
                {
                    Some(record) => {
                        self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                            record.schedule.clone(),
                            true,
                            terminals.socket(),
                        ));
                    }
                    None => self.error = format!("Schedule {id} no longer exists."),
                }
                None
            }
            Entry::Task(id) => {
                self.open_tasks(terminals.socket(), false);
                if let Some(screen) = &mut self.tasks_screen {
                    screen.select_task(&id);
                }
                None
            }
        }
    }

    /// Selects a project's session row, as a launch's place.
    fn select_session(&mut self, name: &str) -> bool {
        match self
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == name)
        {
            Some(row) => {
                self.focus = Focus::Tree;
                self.selected = row;
                true
            }
            None => false,
        }
    }

    /// A project a plugin's page names: its row selected in the tree, and
    /// its `vendetta.toml`'s info when that waits on the owner.
    fn open_project_named(&mut self, name: &str) {
        self.overview = None;
        self.focus = Focus::Tree;
        let project = self
            .rows
            .iter()
            .find(|row| row.kind == Kind::Session && row.label == name)
            .map(|row| row.key.clone());
        let Some(project) = project else {
            self.error = format!("{name} has no session here; clear the filters to see it.");
            return;
        };
        self.expanded.insert(project.clone(), true);
        self.rebuild();
        let waiting = self
            .teams
            .files
            .iter()
            .find(|file| {
                file.project == name && (file.state != "trusted" || !file.pending.is_empty())
            })
            .map(|file| file.folder.clone());
        let key = match &waiting {
            Some(folder) => crate::project_file_ui::file_row_key(folder),
            None => project,
        };
        if let Some(row) = self.rows.iter().position(|row| row.key == key) {
            self.selected = row;
            self.keep_visible();
        }
        if let Some(folder) = waiting {
            self.help_scroll = 0;
            self.mode = Mode::FileInfo(folder);
        }
    }

    /// Opens the schedules: the first schedule's, else a new one for the
    /// selection.
    fn open_schedule_list(&mut self, socket: &std::path::Path) {
        match self.schedules.first() {
            Some(record) => {
                self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                    record.schedule.clone(),
                    true,
                    socket,
                ))
            }
            None => self.open_schedules(socket),
        }
    }

    fn open_schedules(&mut self, socket: &std::path::Path) {
        if let Some(record) = self
            .rows
            .get(self.selected)
            .filter(|_| self.focus == Focus::Tree)
            .and_then(|row| row.key.strip_prefix("cron:"))
            .and_then(|id| self.schedules.iter().find(|r| r.schedule.id == id))
        {
            self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                record.schedule.clone(),
                true,
                socket,
            ));
            return;
        }
        let mut seed = vendetta_schedule::Schedule {
            master: false,
            guard: None,
            source: None,
            plugin: None,
            placement: None,
            id: String::new(),
            cron: Some("0 9 * * *".into()),
            at: None,
            timezone: vendetta_schedule::local_zone(),
            enabled: true,
            provider: crate::launch_options::default_provider().to_string(),
            session_id: None,
            session_file: None,
            reuse: false,
            cwd: String::new(),
            tmux_session: String::new(),
            prompt: String::new(),
        };
        if let Some(entry) = self.selected_entry() {
            seed.provider.clone_from(&entry.provider);
            seed.session_id = Some(entry.session_id.clone());
            seed.session_file =
                (!entry.session_file.is_empty()).then(|| entry.session_file.clone());
            seed.cwd.clone_from(&entry.cwd);
            seed.tmux_session.clone_from(&entry.project);
        } else if let Some(row) = self.rows.get(self.selected) {
            if row.kind == Kind::Session {
                seed.tmux_session.clone_from(&row.label);
            }
            if let Some(pane) = self.selected_pane() {
                seed.cwd.clone_from(&pane.cwd);
                seed.tmux_session = pane.project().to_owned();
                // A representative pane is not an exact agent selection.
                let agents: Vec<_> = row
                    .members
                    .iter()
                    .flat_map(|i| &self.panes[*i].agents)
                    .collect();
                if let [agent] = agents.as_slice() {
                    seed.provider = agent.provider.to_string();
                    seed.session_id = Some(agent.session_id.clone());
                    if let Some(source) = row.members.iter().map(|i| &self.panes[*i]).find(|p| {
                        p.agents
                            .iter()
                            .any(|a| a.pid == agent.pid && a.provider == agent.provider)
                    }) {
                        seed.cwd.clone_from(&source.cwd);
                    }
                    seed.session_file = self
                        .history
                        .iter()
                        .find(|entry| {
                            agent.provider == entry.provider
                                && entry.pid == agent.pid
                                && row
                                    .members
                                    .iter()
                                    .any(|i| entry.matches_pane(&self.panes[*i]))
                                && entry.session_id == agent.session_id
                                && !entry.session_file.is_empty()
                        })
                        .map(|entry| entry.session_file.clone());
                } else if !agents.is_empty() {
                    // Require a deliberate exact ID or explicit switch to new mode.
                    seed.session_id = Some(String::new());
                }
            }
        }
        self.schedule_manager = Some(crate::scheduling_ui::Manager::new(seed, false, socket));
    }

    fn open_tasks(&mut self, socket: &std::path::Path, calendar: bool) {
        if matches!(self.hub, crate::tasks_ui::Hub::Off) {
            self.error = "Tasks need a plugin that serves them, such as personal-hub, and the chooser on the worker's tmux server.".into();
            return;
        }
        let mut screen = crate::tasks_ui::Screen::new(socket, self.hub_refresh.clone());
        if calendar {
            screen = screen.calendar();
        }
        let project = self
            .selected_pane()
            .map(|pane| pane.project().to_owned())
            .or_else(|| {
                self.rows
                    .get(self.selected)
                    .filter(|row| self.focus == Focus::Tree && row.kind == Kind::Session)
                    .map(|row| row.label.clone())
            });
        if let Some(project) = project {
            screen.select_project(&self.hub, &project);
        }
        self.tasks_screen = Some(screen);
    }

    /// The projects view: the projects in one list, and the selected
    /// project's agents, as the tree shows them, in another.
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
            .filter(|i| self.rows[*i].archive.is_some())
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

    /// A live agent as team actions name it, once the worker has listed it.
    fn team_agent(
        &self,
        agent: &vendetta_protocol::agent::Agent,
        project: &str,
        cwd: &str,
    ) -> Option<TeamAgent> {
        let key = self.teams.key(agent)?.to_owned();
        Some(TeamAgent {
            name: if agent.title.is_empty() {
                crate::harnesses::name(agent.provider.as_str())
            } else {
                clean(&agent.title)
            },
            project: project.to_owned(),
            cwd: cwd.to_owned(),
            provider: agent.provider.to_string(),
            master: self.teams.masters.contains(&key),
            manager: self.teams.managers.contains(&key),
            managers: self.teams.managers_of(&key).to_vec(),
            key,
        })
    }

    /// Whether `pid` is the handle of another worker's agent or conversation.
    fn on_another_worker(&self, pid: u32) -> bool {
        self.sandbox(pid)
            .is_some_and(|sandbox| sandbox.worker.is_some())
    }

    /// Whether a row stands for another worker's agent or conversation.
    fn row_elsewhere(&self, row: &Row) -> bool {
        row.archive
            .and_then(|index| self.history.get(index))
            .is_some_and(|entry| self.on_another_worker(entry.pid))
            || row
                .agents
                .iter()
                .any(|&index| self.on_another_worker(self.unplaced[index].pid))
    }

    /// What a Delete of a row on another worker names: each agent by its
    /// wrapped conversation key.
    fn elsewhere_agents(&self, row: &Row) -> Vec<TeamAgent> {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return vec![self.entry_agent(entry)];
        }
        row.agents
            .iter()
            .map(|&index| &self.unplaced[index])
            .filter_map(|agent| {
                let sandbox = self.sandbox(agent.pid)?;
                let mut named = self
                    .team_agent(agent, &self.unplaced_project(agent), &agent.cwd)
                    .unwrap_or(TeamAgent {
                        key: String::new(),
                        name: if agent.title.is_empty() {
                            crate::harnesses::name(agent.provider.as_str())
                        } else {
                            clean(&agent.title)
                        },
                        project: self.unplaced_project(agent),
                        cwd: agent.cwd.clone(),
                        provider: agent.provider.to_string(),
                        master: false,
                        manager: false,
                        managers: Vec::new(),
                    });
                named.key.clone_from(&sandbox.conversation_key);
                Some(named)
            })
            .collect()
    }

    /// A recorded conversation as team actions name it.
    fn entry_agent(&self, entry: &vendetta_protocol::history::Entry) -> TeamAgent {
        let key = self.conversation(entry);
        let title = clean(&entry.title.clone());
        TeamAgent {
            name: if title.is_empty() {
                crate::harnesses::name(&entry.provider)
            } else {
                title
            },
            project: entry.project.clone(),
            cwd: entry.cwd.clone(),
            provider: entry.provider.clone(),
            master: self.teams.masters.contains(&key),
            manager: self.teams.managers.contains(&key),
            managers: self.teams.managers_of(&key).to_vec(),
            key,
        }
    }

    /// The agents a tab, pane, or conversation row stands for.
    fn row_team_agents(&self, row: &Row) -> Vec<TeamAgent> {
        if row.kind == Kind::Session {
            return Vec::new();
        }
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return vec![self.entry_agent(entry)];
        }
        let mut agents = Vec::new();
        for &member in &row.members {
            let pane = &self.panes[member];
            agents.extend(
                pane.agents
                    .iter()
                    .filter_map(|agent| self.team_agent(agent, pane.project(), &pane.cwd)),
            );
        }
        for &index in &row.agents {
            let agent = &self.unplaced[index];
            agents.extend(self.team_agent(agent, &self.unplaced_project(agent), &agent.cwd));
        }
        agents
    }

    /// The tagged rows' agents in the tree's order, each once.
    fn tagged_team_agents(&self) -> Vec<TeamAgent> {
        let mut agents: Vec<TeamAgent> = Vec::new();
        for row in self.rows.iter().filter(|row| self.tags.contains(&row.key)) {
            for agent in self.row_team_agents(row) {
                if !agents.iter().any(|known| known.key == agent.key) {
                    agents.push(agent);
                }
            }
        }
        agents
    }

    /// The selection's agents: the selected history entry's, or the row's.
    fn selected_team_agents(&self) -> Vec<TeamAgent> {
        if self.focus == Focus::History {
            return self
                .selected_history()
                .map(|entry| vec![self.entry_agent(entry)])
                .unwrap_or_default();
        }
        self.rows
            .get(self.selected)
            .map(|row| self.row_team_agents(row))
            .unwrap_or_default()
    }

    /// Why these agents cannot be a new manager's team, if they cannot.
    fn team_refusal(&self, members: &[TeamAgent]) -> Option<String> {
        members
            .iter()
            .any(|member| member.master)
            .then(|| "The Master never joins a team; untag it.".into())
    }

    /// Whether a row stands for one agent, a manager.
    fn manages(&self, row: &Row) -> bool {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return self.teams.managers.contains(&self.conversation(entry));
        }
        if row.kind == Kind::Session {
            return false;
        }
        let mut agents = row_agents(row, &self.panes, &self.unplaced);
        match (agents.next(), agents.next()) {
            (Some(agent), None) => self.teams.manages(agent),
            _ => false,
        }
    }

    /// The one conversation a row stands for: its archive's, or its one agent's.
    fn row_conversation(&self, row: &Row) -> Option<String> {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return Some(self.conversation(entry));
        }
        if row.kind == Kind::Session {
            return None;
        }
        let mut agents = row_agents(row, &self.panes, &self.unplaced);
        match (agents.next(), agents.next()) {
            (Some(agent), None) => self.teams.key(agent).map(str::to_owned),
            _ => None,
        }
    }

    /// The member tag a row shows: its managers' names, or, drawn beneath
    /// one of them, the others it has.
    fn row_member_tag(&self, row: &Row) -> Option<String> {
        let key = self.row_conversation(row)?;
        let managers = self.teams.managers_of(&key);
        if managers.is_empty() {
            return None;
        }
        let beneath = row
            .parent
            .as_deref()
            .and_then(|parent| self.rows.iter().find(|other| other.key == parent))
            .and_then(|parent| {
                row_agents(parent, &self.panes, &self.unplaced)
                    .filter_map(|agent| self.teams.key(agent))
                    .find(|above| managers.iter().any(|manager| manager == above))
                    .map(str::to_owned)
            });
        match beneath {
            Some(manager) => self.teams.others_tag(&key, &manager),
            None => self.teams.member_tag(&key),
        }
    }

    /// A file's declared agents that get a row of their own: those not
    /// running, nor superseded (which run as ordinary agents).
    fn placeholders<'a>(
        &self,
        file: &'a crate::project_file_ui::File,
    ) -> impl Iterator<Item = &'a crate::project_file_ui::Agent> {
        file.agents
            .iter()
            .filter(|agent| !matches!(agent.state, "running" | "superseded"))
    }

    /// A project row's mark for its file, while it needs the owner.
    fn file_span(&self, row: &Row) -> Option<Span<'static>> {
        let icon = self.row_file(row)?.icon()?;
        Some(Span::styled(
            format!(" {}", self.icons.get(icon)),
            Style::default().fg(match icon {
                Icon::Invalid => RED,
                _ => YELLOW,
            }),
        ))
    }

    /// The project file of the project row `row`.
    fn row_file(&self, row: &Row) -> Option<&crate::project_file_ui::File> {
        if row.kind != Kind::Session {
            return None;
        }
        self.teams
            .files
            .iter()
            .find(|file| file.project == row.label)
    }

    /// The project file a project's file row stands for.
    fn file_of_row(&self, row: &Row) -> Option<&crate::project_file_ui::File> {
        let folder = row
            .key
            .strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX)?;
        self.teams.files.iter().find(|file| file.folder == folder)
    }

    /// The declared agent a row stands for while it is not running.
    fn placeholder(
        &self,
        row: &Row,
    ) -> Option<(
        &crate::project_file_ui::File,
        &crate::project_file_ui::Agent,
    )> {
        let rest = row.key.strip_prefix(crate::project_file_ui::ROW_PREFIX)?;
        let (folder, id) = rest.rsplit_once('\x1f')?;
        let file = self.teams.files.iter().find(|file| file.folder == folder)?;
        Some((file, file.agents.iter().find(|agent| agent.id == id)?))
    }

    /// A listed row's project-file mark: its conversation's `declared`, or
    /// superseded when its file no longer manages it.
    fn row_declared(&self, row: &Row) -> Option<crate::project_file_ui::Mark> {
        let key = self.row_conversation(row)?;
        if let Some(mark) = self.teams.declared.get(&key) {
            return Some(mark.clone());
        }
        self.teams.files.iter().find_map(|file| {
            let agent = file.agents.iter().find(|agent| {
                agent.state == "superseded" && agent.conversation_key.as_deref() == Some(&key)
            })?;
            Some(crate::project_file_ui::Mark {
                folder: file.folder.clone(),
                id: agent.id.clone(),
                state: agent.state.to_owned(),
                reason: agent.reason.clone(),
            })
        })
    }

    /// A declared row's badges: the file's mark and its state's icon, or a
    /// superseded one's mark alone.
    fn declared_badges(&self, state: &str, reason: Option<&str>) -> String {
        let mut badges = String::new();
        if state != "superseded" {
            badges.push_str(self.icons.get(Icon::Declared));
            badges.push(' ');
        }
        if let Some(icon) = crate::project_file_ui::agent_icon(state, reason) {
            badges.push_str(self.icons.get(icon));
            badges.push(' ');
        }
        badges
    }

    /// What the preview shows in place of a terminal: the selected project's
    /// file while it needs the owner, or a declared agent not running yet.
    fn selection_detail(&self) -> Option<Vec<Line<'static>>> {
        if self.focus != Focus::Tree {
            return None;
        }
        let row = self.rows.get(self.selected)?;
        let trust = self.config.keys.label(Action::Trust);
        if let Some(file) = self
            .file_of_row(row)
            .or_else(|| self.row_file(row).filter(|file| file.icon().is_some()))
        {
            return Some(crate::project_file_ui::detail(file, &self.icons, &trust));
        }
        let (file, agent) = self.placeholder(row)?;
        let mut lines = vec![
            crate::project_file_ui::agent_line(agent, &self.icons),
            Line::raw(""),
            Line::styled(
                format!(
                    "{} {} in {}/vendetta.toml",
                    self.icons.get(Icon::Declared),
                    agent.id,
                    file.folder.trim_end_matches('/')
                ),
                Style::default().fg(MUTED),
            ),
        ];
        if let Some(manager) = &agent.manager {
            lines.push(Line::styled(
                format!("In {}'s team", file.name_of(manager)),
                Style::default().fg(MUTED),
            ));
        }
        let next = match agent.state {
            "paused" | "idle_stopped" | "failed" => format!(
                "{} starts it again.",
                self.config.keys.label(Action::Confirm)
            ),
            "awaiting_approval" => format!("{trust} approves it."),
            "untrusted" => format!("{trust} lists what the file starts and trusts it."),
            _ => "The worker starts it shortly.".into(),
        };
        lines.push(Line::raw(""));
        lines.push(Line::raw(next));
        Some(lines)
    }

    /// Why the selection cannot be renamed here: its project file names it.
    fn named_in_file(&self) -> Option<String> {
        let (folder, id) = match self
            .rows
            .get(self.selected)
            .and_then(|row| self.placeholder(row))
        {
            Some((file, agent)) if self.focus == Focus::Tree => {
                (file.folder.clone(), agent.id.clone())
            }
            _ => {
                let key = match self.selected_entry() {
                    Some(entry) => self.conversation(entry),
                    None => self.row_conversation(self.rows.get(self.selected)?)?,
                };
                let mark = self.teams.declared.get(&key)?;
                (mark.folder.clone(), mark.id.clone())
            }
        };
        Some(format!(
            "Its project's vendetta.toml names it; rename it there: name in [agents.{id}] of {}/vendetta.toml.",
            folder.trim_end_matches('/')
        ))
    }

    /// What the trust key does for the selection, when it applies: in the
    /// tree, on a project with a file, or a declared agent awaiting approval
    /// or whose file is untrusted.
    fn trust_hint(&self) -> Option<&'static str> {
        if self.focus != Focus::Tree {
            return None;
        }
        let row = self.rows.get(self.selected)?;
        let file = match self.placeholder(row) {
            Some((_, agent)) if agent.state == "awaiting_approval" => return Some("approve"),
            Some((file, _)) if file.state == "untrusted" => file,
            Some(_) => return None,
            None if row.kind == Kind::Session => self.row_file(row)?,
            None => self.file_of_row(row)?,
        };
        file_actions(file)
    }

    /// A tree row's label as its place (`2: `, or another project's
    /// `project / `), its name, and its tail (the active tab's mark).
    fn label_parts<'a>(&self, row: &Row, label: &'a str) -> (&'a str, &'a str, &'a str) {
        let mut places = Vec::new();
        if let Some(p) = row.pane.and_then(|index| self.panes.get(index)) {
            places.push(format!("{} / ", p.project()));
            if row.kind == Kind::Window {
                places.push(format!("{}: ", p.window_index));
            }
        }
        if let Some(&index) = row.agents.first() {
            places.push(format!(
                "{} / ",
                self.unplaced_project(&self.unplaced[index])
            ));
        }
        if row.archive.is_some()
            && let Some((index, _)) = label.split_once(": ")
            && index.chars().all(|ch| ch.is_ascii_digit())
        {
            places.push(format!("{index}: "));
        }
        let place = places
            .iter()
            .find(|place| label.starts_with(place.as_str()))
            .map_or(0, String::len);
        let (place, rest) = label.split_at(place);
        let active = format!(" {}", self.icons.get(Icon::Active));
        match rest.strip_suffix(active.as_str()) {
            Some(name) => (place, name, &rest[name.len()..]),
            None => (place, rest, ""),
        }
    }

    /// A row's `place`, `name`, and `tail` in `cells`, with its team's tags
    /// around the name: the name gives way before the tags, the tail before
    /// the name, and the place keeps at most half the row.
    fn tagged(
        &self,
        (place, name, tail): (&str, &str, &str),
        manager: bool,
        member: Option<&str>,
        cells: usize,
        style: Style,
    ) -> Vec<Span<'static>> {
        let place = if team::width(place) > cells / 2 {
            team::head(place, cells / 2)
        } else {
            place.to_owned()
        };
        let rest = cells.saturating_sub(team::width(&place));
        let whole = team::fit(
            name,
            manager,
            self.icons.get(Icon::Manager),
            member,
            usize::MAX,
        );
        let tail_room = if whole.width() + team::width(tail) <= rest {
            team::width(tail)
        } else {
            team::width(tail).min(rest / 3)
        };
        let fitted = team::fit(
            name,
            manager,
            self.icons.get(Icon::Manager),
            member,
            rest - tail_room,
        );
        let tail = team::head(tail, rest.saturating_sub(fitted.width()));
        let mut spans = Vec::new();
        if !place.is_empty() {
            spans.push(Span::styled(place, style));
        }
        if !fitted.manager.is_empty() {
            spans.push(Span::styled(
                fitted.manager,
                Style::default().fg(MANAGER).bold(),
            ));
        }
        spans.push(Span::styled(fitted.name, style));
        if !fitted.member.is_empty() {
            spans.push(Span::styled(fitted.member, Style::default().fg(MEMBER)));
        }
        if !tail.is_empty() {
            spans.push(Span::styled(tail, style));
        }
        spans
    }

    /// The manager whose team model and effort the team choice key changes:
    /// the selection's one manager.
    fn team_choice_manager(&self) -> Result<TeamAgent, String> {
        let mut managers: Vec<_> = self
            .selected_team_agents()
            .into_iter()
            .filter(|agent| agent.manager)
            .collect();
        match managers.len() {
            1 => Ok(managers.remove(0)),
            0 => Err(format!(
                "{} sets a manager's team model and effort; select a manager.",
                self.config.keys.label(Action::TeamChoice)
            )),
            _ => Err("The selection shows several managers; select the one to change.".into()),
        }
    }

    /// Asks to release the tagged agents, or else the selection's, from
    /// their teams; a manager among them stops managing.
    /// The folder and branch of a row's one agent; none for a row of several.
    fn row_folder_branch(&self, row: &Row) -> Option<(String, String)> {
        let mut agents = row_agents(row, &self.panes, &self.unplaced);
        let agent = agents.next()?;
        if agents.next().is_some() {
            return None;
        }
        Some((agent.cwd.clone(), self.teams.agent_branch(agent).to_owned()))
    }

    /// Whether a row's conversation, or any of a tab's, is in `set`: the
    /// muted, kept, or ephemeral ones.
    fn row_in(&self, row: &Row, set: &HashSet<String>) -> bool {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return self.entry_in(entry, set);
        }
        row.kind != Kind::Session
            && row_agents(row, &self.panes, &self.unplaced)
                .any(|agent| self.teams.key(agent).is_some_and(|key| set.contains(key)))
    }

    fn entry_in(&self, entry: &vendetta_protocol::history::Entry, set: &HashSet<String>) -> bool {
        set.contains(&self.conversation(entry))
    }

    /// When auto-delete deletes an exited conversation, as "deletes in 2d".
    fn deletes_in(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if !entry.exited {
            return None;
        }
        let at = *self.teams.deletes.get(&self.conversation(entry))?;
        Some(deletes_in(at, chrono::Utc::now().timestamp_millis()))
    }

    /// A live agent a Stop has not ended, as "stopping 0:07", or "force stop
    /// with S" once it may be.
    fn stopping_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        let at = *self.teams.stopping.get(&self.conversation(entry))?;
        let control =
            vendetta_kit::stop::stop_control(Some(at), chrono::Utc::now().timestamp_millis());
        Some(match control.action.as_deref() {
            Some("force_stop") => format!(
                "did not stop: {} force stops",
                self.config.keys.label(Action::Stop)
            ),
            _ => control.label.to_lowercase(),
        })
    }

    /// A live agent on an older harness build than a launch starts now, as
    /// "Claude 2.1.330 · update available".
    fn update_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        self.update_label(&self.conversation(entry), &entry.provider)
    }

    /// The conversation `key`'s update label, while its agent runs an older build.
    fn update_label(&self, key: &str, provider: &str) -> Option<String> {
        let build = self.teams.builds.get(key)?;
        Some(vendetta_kit::restart::update_label(
            &crate::harnesses::name(provider),
            build.running.as_deref(),
        ))
    }

    /// The selection's update label: one live agent on an older build.
    fn selected_update(&self) -> Option<String> {
        match self.selected_team_agents().as_slice() {
            [agent] => self.update_label(&agent.key, &agent.provider),
            _ => None,
        }
    }

    /// How long a live agent's status has gone unreported, as "status stale
    /// for 3h".
    fn stale_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        let at = *self.teams.stale.get(&self.conversation(entry))?;
        let words = vendetta_kit::words::stale_for(at, chrono::Utc::now().timestamp_millis());
        Some(words.replacen("Status", "status", 1))
    }

    /// The conversations a mark's key changes, the tagged agents' or else
    /// the selection's, and whether it marks them: not when every one is
    /// marked already. `tagged` false takes the selection alone.
    fn mark_targets(&self, mark: Mark, tagged: bool) -> Result<(Vec<String>, bool), String> {
        let tagged = tagged && !self.tags.is_empty();
        let agents = if tagged {
            self.tagged_team_agents()
        } else {
            self.selected_team_agents()
        };
        if agents.is_empty() {
            let (none_tagged, none_selected) = mark.words().empty;
            return Err(if tagged { none_tagged } else { none_selected }.into());
        }
        let set = mark.set(&self.teams);
        let on = !agents.iter().all(|agent| set.contains(&agent.key));
        Ok((agents.into_iter().map(|agent| agent.key).collect(), on))
    }

    /// Where `mark`'s change in flight reports.
    fn marking(&mut self, mark: Mark) -> &mut Option<mpsc::Receiver<MarkOutcome>> {
        match mark {
            Mark::Mute => &mut self.muting,
            Mark::Keep => &mut self.keeping,
        }
    }
}

/// The owner's marks the chooser toggles: muted agents and kept conversations.
#[derive(Clone, Copy)]
enum Mark {
    Mute,
    Keep,
}

/// What the chooser says of a mark.
struct MarkWords {
    /// The key's footer hint: to mark, to unmark.
    hints: (&'static str, &'static str),
    /// While a change is in flight: marking, unmarking.
    progress: (&'static str, &'static str),
    busy: &'static str,
    /// Nothing to change: among the tagged rows, in the selection.
    empty: (&'static str, &'static str),
    failed: &'static str,
}

impl Mark {
    fn set(self, teams: &Teams) -> &HashSet<String> {
        match self {
            Mark::Mute => &teams.muted,
            Mark::Keep => &teams.kept,
        }
    }

    fn set_mut(self, teams: &mut Teams) -> &mut HashSet<String> {
        match self {
            Mark::Mute => &mut teams.muted,
            Mark::Keep => &mut teams.kept,
        }
    }

    fn words(self) -> MarkWords {
        match self {
            Mark::Mute => MarkWords {
                hints: ("mute", "unmute"),
                progress: ("Muting…", "Unmuting…"),
                busy: "A mute is still under way.",
                empty: (
                    "No tagged row has an agent the worker lists.",
                    "Select an agent to mute.",
                ),
                failed: "Mute failed",
            },
            Mark::Keep => MarkWords {
                hints: ("keep", "unkeep"),
                progress: ("Keeping…", "Unkeeping…"),
                busy: "A keep is still under way.",
                empty: (
                    "No tagged row has a conversation the worker lists.",
                    "Select an agent or a conversation to keep.",
                ),
                failed: "Keep failed",
            },
        }
    }

    /// What a finished change says: `count` agents marked when `on`.
    fn done(self, count: usize, on: bool) -> String {
        let plural = if count == 1 { "" } else { "s" };
        let them = if count == 1 { "it" } else { "them" };
        match (self, on) {
            (Mark::Mute, true) => {
                format!("Muted {count} agent{plural}: only their own alerts and timers reach you.")
            }
            (Mark::Mute, false) => format!("Unmuted {count} agent{plural}."),
            (Mark::Keep, true) => {
                format!("Kept {count} conversation{plural}: auto-delete never deletes {them}.")
            }
            (Mark::Keep, false) => format!("Stopped keeping {count} conversation{plural}."),
        }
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
fn place_agents(panes: &mut [Pane], listed: &[serde_json::Value]) -> Vec<Agent> {
    let mut unplaced = Vec::new();
    for value in listed {
        let Ok(agent) = serde_json::from_value::<vendetta_protocol::agent::Agent>(value.clone())
        else {
            continue;
        };
        let pane = value["pane"].as_str().unwrap_or_default();
        // A sandbox agent is never a host pane's, whatever it says.
        if pane.is_empty() || crate::sandboxes_ui::is_handle(agent.pid) {
            unplaced.push(agent);
            continue;
        }
        let server = value["server_key"].as_str().unwrap_or_default();
        for target in panes
            .iter_mut()
            .filter(|target| target.id == pane && target.server == server)
        {
            target.agents.push(agent.clone());
        }
    }
    unplaced
}

/// Text as a search compares it: without case or diacritics, as the apps do.
pub(crate) trait Folded {
    fn folded(&self) -> String;
}

impl Folded for str {
    fn folded(&self) -> String {
        vendetta_kit::fold::fold(self)
    }
}

/// A live agent's conversation key, as `list_agents` reports it.
pub(crate) fn live_key(provider: &str, pid: u32, session_id: &str) -> String {
    let start = if session_id.is_empty() {
        vendetta_ui_common::process::process_start(pid)
    } else {
        String::new()
    };
    vendetta_protocol::conversation_key(
        vendetta_ui_common::process::boot_id(),
        provider,
        pid,
        &start,
        session_id,
    )
}

/// Brings forward the desktop window that holds process `pid`, through the
/// worker, which asks whichever plugin serves the desktop.
pub(crate) fn focus_window(pid: u32) -> Result<()> {
    let worker = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "desktop")
        .context("Bringing a window forward needs the worker")?;
    worker.call_timeout(
        vendetta_protocol::rpc::desktop::FOCUS_WINDOW,
        serde_json::json!({ "pid": pid }),
        Duration::from_secs(6),
    )?;
    Ok(())
}

/// The worker's deletion plan for `targets` and `entries`, with the topics
/// and chats bound to each and the selection's `scopes`: the plan the owner
/// confirms and hands back to `delete_selection`.
fn planned(
    server: &str,
    targets: Vec<(Kind, TerminalRef)>,
    panes: &[Pane],
    entries: Vec<vendetta_protocol::history::Entry>,
    scopes: Vec<vendetta_protocol::deletion::SelectionScope>,
) -> Result<Deletion> {
    if cfg!(test) {
        // Unit tests never reach a worker: the plan as it would come, with no chats.
        let mut plan = Deletion::new(
            server,
            targets,
            panes,
            entries
                .into_iter()
                .map(|entry| (entry, Vec::new()))
                .collect(),
        );
        plan.scoped_members = Deletion::scope_members(&scopes, panes);
        plan.scopes = scopes;
        return Ok(plan);
    }
    let worker = vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "chooser")
        .context("Deleting needs the worker; start it with `vendetta notify start`")?;
    let planned = worker.request(&vendetta_protocol::rpc::deletions::PlanSelection {
        targets,
        entries,
        scopes,
    })?;
    let mut plan = planned.plan;
    plan.places = planned.places;
    Ok(plan)
}

/// A project header's session, from the worker: the existing one, or a new
/// shell in the directory it recorded.
fn open_project(
    socket: &std::path::Path,
    entry: vendetta_protocol::history::Entry,
) -> Result<TerminalRef> {
    crate::server::shared(socket)?
        .request(&vendetta_protocol::rpc::desktop::OpenProject { entry })?
        .location
        .context("The worker opened no session for this project")
}

/// Restores an exited conversation through the worker's `resume_agent`, which
/// revalidates the exact entry and claims it once before launching.
/// What deleting a sandbox conversation shows, and the plan that goes back:
/// the worker's `plan_history_deletion` answer is `{sandbox, inner, host}`,
/// the sandbox's own plan with the host's topics and chats as a [`Deletion`].
fn sandbox_deletion(
    planned: &vendetta_protocol::rpc::deletions::HistoryDeletionPlan,
    entry: &vendetta_protocol::history::Entry,
) -> Result<(Deletion, serde_json::Value)> {
    let vendetta_protocol::rpc::deletions::HistoryPlan::Sandbox { host, .. } = &planned.plan else {
        anyhow::bail!("The worker's plan has no host part to confirm");
    };
    let mut deletion: Deletion = host.clone();
    anyhow::ensure!(
        deletion.only_one_conversation(),
        "The worker planned more than this conversation"
    );
    // Shown as the chooser lists it; the worker's own plan is what is sent.
    deletion.entries[0].0 = entry.clone();
    deletion.places = deletion.entries[0]
        .1
        .iter()
        .cloned()
        .zip(planned.topics.iter().cloned())
        .collect();
    Ok((deletion, serde_json::to_value(&planned.plan)?))
}

/// The worker call a confirmed deletion makes. A sandbox conversation goes
/// only as the worker's own plan (`delete_history`), which deletes it inside
/// its sandbox; `delete_selection` deletes only here, so it never carries one.
fn deletion_request(
    deletion: &Deletion,
    sandbox_plan: Option<&serde_json::Value>,
) -> Result<(&'static str, serde_json::Value)> {
    match sandbox_plan {
        Some(plan) => Ok((<DeleteHistory>::METHOD, DeleteHistory { plan }.params()?)),
        None => {
            anyhow::ensure!(
                !deletion
                    .entries
                    .iter()
                    .any(|(entry, _)| crate::sandboxes_ui::is_handle(entry.pid)),
                "A sandbox's conversation is deleted on its own, inside its sandbox; select it alone."
            );
            Ok((
                <DeleteSelection>::METHOD,
                DeleteSelection { plan: deletion }.params()?,
            ))
        }
    }
}

fn restore(
    socket: &std::path::Path,
    server_key: &str,
    entry: &vendetta_protocol::history::Entry,
) -> Result<TerminalRef> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    let receipt = server.request(&ResumeAgent { id })?;
    restored(&receipt, |key| {
        crate::sandboxes_ui::focus(socket, server_key, key)
    })
}

/// Resumes a conversation another person shares, in their sandbox, through
/// the worker, which forwards it to theirs. Nothing here shows it: it is
/// listed once it starts.
fn resume_shared(
    socket: &std::path::Path,
    entry: &vendetta_protocol::history::Entry,
) -> Result<()> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    server.request(&ResumeAgent { id })?;
    Ok(())
}

/// The worker's id for a history entry on `server`'s connection.
fn history_id(
    server: &crate::server::Server,
    entry: &vendetta_protocol::history::Entry,
) -> Result<String> {
    let listed = server.call("list_history", serde_json::json!({}))?;
    let mut entries = listed["entries"].as_array().cloned().unwrap_or_default();
    // Sandbox conversations match by their handles, as the chooser lists them.
    crate::sandboxes_ui::assign(&mut entries);
    entries
        .iter()
        .find(|value| {
            serde_json::from_value::<vendetta_protocol::history::Entry>(serde_json::Value::clone(
                value,
            ))
            .is_ok_and(|found| {
                found.agent_key() == entry.agent_key() && found.session_id == entry.session_id
            })
        })
        .and_then(|value| value["id"].as_str())
        .context("This conversation is no longer in the worker's history")
        .map(str::to_owned)
}

/// Where a `resume_agent` receipt says the conversation resumed. One resumed
/// in its sandbox opens through `open_sandbox`, the worker's
/// `focus_sandbox_agent`: the receipt's `server_key`, `target`, and `pane`
/// are the sandbox's own, never a place here.
fn restored(
    receipt: &vendetta_protocol::rpc::launch::Resumed,
    open_sandbox: impl FnOnce(&str) -> Result<TerminalRef>,
) -> Result<TerminalRef> {
    if receipt.sandbox.is_some() {
        if let Some(key) = &receipt.process_key {
            return open_sandbox(key);
        }
        // Not listed yet: the host attach pane the receipt names, as the sandbox last selected it.
        anyhow::ensure!(
            !receipt.target.is_empty(),
            "It resumed in its sandbox, which has no attach pane open here yet"
        );
    }
    let field = |key: &str, value: &str| {
        anyhow::ensure!(!value.is_empty(), "Restore receipt has no {key}");
        Ok(value.to_owned())
    };
    Ok(TerminalRef::new(
        field("server_key", &receipt.server_key)?,
        field("target", &receipt.target)?,
    ))
}

/// Releases `agents` from their teams through the worker, which tells each
/// manager that keeps its team. Never retried.
/// What a mute or keep did: the conversations it changed and whether they
/// are marked now, or why it failed.
type MarkOutcome = Result<(Vec<String>, bool), String>;

/// "deletes in 2d": whole days, hours under a day, minutes under an hour,
/// rounded down as the apps show it; "deletes soon" under a minute or once due.
fn deletes_in(at_ms: i64, now_ms: i64) -> String {
    let minutes = (at_ms - now_ms).div_euclid(60_000);
    if minutes < 1 {
        "deletes soon".into()
    } else if minutes < 60 {
        format!("deletes in {minutes}m")
    } else if minutes < 1440 {
        format!("deletes in {}h", minutes / 60)
    } else {
        format!("deletes in {}d", minutes / 1440)
    }
}

fn chooser_ancestor(pid: u32) -> bool {
    let mut current = std::process::id();
    for _ in 0..128 {
        if current == pid {
            return true;
        }
        let Some((parent, _)) = vendetta_protocol::process::info(current) else {
            return false;
        };
        if parent == 0 || parent == current {
            return false;
        }
        current = parent;
    }
    false
}

mod chat_panel;
mod chats;
mod draw;
mod event_loop;
mod keys;
mod rebuild;
mod screen;
mod switcher;

pub use event_loop::run;
use keys::Flow;
pub(crate) use screen::{Keyed, Screen, ScreenContext};

#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod tests;
