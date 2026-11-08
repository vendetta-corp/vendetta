use crate::{
    chooser_layout::Panel,
    codex::{Discovered, State},
    config::{Config, Expand, Focus, Sort, View},
    graphics::{IconRenderer, LargeIcon},
    host::{Host, Hosts, KeyPress, Pane, Pin, TerminalRef, Typed},
    icons::{Icon, IconSet},
    keys::Action,
    preview::{Preview, Scroll},
};
use anyhow::{Context, Result};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind},
    execute,
};
use muxscope_protocol::Provider;
use muxscope_ui_common::team;
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};
use std::{
    collections::{HashMap, HashSet},
    sync::mpsc,
    time::{Duration, Instant},
};

const BG: Color = Color::Rgb(24, 24, 37);
const FG: Color = Color::Rgb(205, 214, 244);
const MUTED: Color = Color::Rgb(127, 132, 156);
const BLUE: Color = Color::Rgb(137, 180, 250);
const GREEN: Color = Color::Rgb(166, 227, 161);
const YELLOW: Color = Color::Rgb(249, 226, 175);
const RED: Color = Color::Rgb(243, 139, 168);
/// A manager's mark: its agents are listed beneath it.
pub(crate) const MANAGER: Color = Color::Rgb(245, 194, 231);
/// A member tag: its manager's color, quieter than the Manager tag.
pub(crate) const MEMBER: Color = Color::Rgb(176, 140, 168);
const KEPT: Color = Color::Rgb(116, 199, 236);
/// The preview's server key for a machine agent's screen, which the worker
/// serves: never a tmux server's.
const MACHINE_PREVIEW: &str = "\x1fmachine";
/// Row key suffix for a session's folded group of finished one-time schedules.
const PAST_SCHEDULES: &str = "\x1fpast-schedules";

use crate::deletion::{Deletion, Kind, SelectionScope};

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
                Kind::Session => {
                    return panes
                        .iter()
                        .find(|pane| pane.session_name == self.label)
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

/// Who manages whom, as the worker lists its agents and their history.
#[derive(Clone, Debug, Default)]
struct Teams {
    /// Each live agent's conversation, by provider and PID.
    live: HashMap<(Provider, u32), String>,
    /// Conversations that manage a team.
    managers: HashSet<String>,
    /// Each member's manager, by conversation.
    managed_by: HashMap<String, String>,
    /// Each listed conversation's name: its title, else its provider.
    names: HashMap<String, String>,
    /// Conversations the owner or their manager muted.
    muted: HashSet<String>,
    /// Conversations the owner keeps from auto-delete.
    kept: HashSet<String>,
    /// When auto-delete deletes each exited conversation it will, by conversation.
    deletes: HashMap<String, i64>,
    /// Project machines' agents and conversations, by their handles.
    machines: crate::machines_ui::Machines,
    /// Conversations a project file declares, by conversation.
    declared: HashMap<String, crate::project_file_ui::Mark>,
    /// Every project file and its declared agents, as `project_files` lists them.
    files: Vec<crate::project_file_ui::File>,
    /// Why the last `project_files` did not read back.
    files_error: Option<String>,
}

impl Teams {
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
            if let Some(at) = value["deletes_ms"].as_i64() {
                teams.deletes.insert(key.to_owned(), at);
            }
            if let Some(manager) = value["managed_by"].as_str() {
                teams.managed_by.insert(key.to_owned(), manager.to_owned());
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
                Provider::parse(value["provider"].as_str().unwrap_or_default())
                    .map_or("agent", crate::dialog::provider_name)
            };
            teams
                .names
                .entry(key.to_owned())
                .or_insert_with(|| clean(name));
        }
        for value in agents {
            if let (Some(provider), Some(pid), Some(key)) = (
                Provider::parse(value["provider"].as_str().unwrap_or_default()),
                value["pid"]
                    .as_u64()
                    .and_then(|pid| u32::try_from(pid).ok()),
                value["conversation_key"].as_str(),
            ) {
                teams.live.insert((provider, pid), key.to_owned());
            }
        }
        // A team that loops, which the worker never makes, nests nowhere.
        let looping: Vec<String> = teams
            .managed_by
            .keys()
            .filter(|key| teams.loops(key))
            .cloned()
            .collect();
        for key in looping {
            teams.managed_by.remove(&key);
        }
        teams
    }

    /// Whether following `key`'s managers comes back to it.
    fn loops(&self, key: &str) -> bool {
        let mut seen = HashSet::new();
        let mut current = key;
        while let Some(manager) = self.managed_by.get(current) {
            if manager == key {
                return true;
            }
            if !seen.insert(manager.as_str()) {
                return false;
            }
            current = manager;
        }
        false
    }

    /// Whether the conversation `key` is in `manager`'s team at any depth.
    fn under(&self, key: &str, manager: &str) -> bool {
        let mut seen = HashSet::new();
        let mut current = key;
        while let Some(above) = self.managed_by.get(current) {
            if above == manager {
                return true;
            }
            if !seen.insert(above.as_str()) {
                return false;
            }
            current = above;
        }
        false
    }

    /// A live agent's conversation.
    fn key(&self, agent: &crate::codex::Agent) -> Option<&str> {
        self.live
            .get(&(agent.provider, agent.pid))
            .map(String::as_str)
    }

    /// The manager of a live agent, when it is a member of a team.
    fn manager_of(&self, agent: &crate::codex::Agent) -> Option<&str> {
        self.managed_by.get(self.key(agent)?).map(String::as_str)
    }

    fn manages(&self, agent: &crate::codex::Agent) -> bool {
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

    /// The member tag of the conversation `key`: `↳` and its manager's name,
    /// none when it is in no team or its manager is not listed.
    fn member_tag(&self, key: &str) -> Option<String> {
        let manager = self.managed_by.get(key)?;
        team::manager_name(self.names.get(manager)?).map(|name| team::member_tag(&name))
    }

    /// How many members a manager's team has.
    fn members(&self, manager: &str) -> usize {
        self.managed_by
            .values()
            .filter(|key| *key == manager)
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
    provider: Option<Provider>,
    master: bool,
    manager: bool,
    managed_by: Option<String>,
}

/// The row a manager's members show beneath: its pane, or its agent outside tmux.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Anchor {
    Pane(usize),
    Hostless(usize),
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
    muxscope_protocol::state_directory().join("chooser.json")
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

/// Remembers any choice beside the others, as `remember` does.
fn remember_value(name: &str, value: serde_json::Value) {
    let path = chooser_state();
    let temporary = path.with_extension(format!("json.{}", std::process::id()));
    let mut choices = chooser_choices();
    choices[name] = value;
    let saved = muxscope_protocol::private_state_directory(&muxscope_protocol::state_directory())
        .and_then(|()| {
            std::fs::write(&temporary, choices.to_string())?;
            std::fs::rename(&temporary, &path)?;
            Ok(())
        });
    if saved.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Whether exited conversations were hidden when the chooser last changed it.
fn load_hide_exited() -> bool {
    remembered("hide_exited").unwrap_or(false)
}

fn save_hide_exited(hide: bool) {
    remember("hide_exited", hide);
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

/// The project file rows the owner opened or folded, by folder.
fn load_file_open() -> HashMap<String, bool> {
    chooser_choices()["project_file_open"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(folder, open)| Some((folder.clone(), open.as_bool()?)))
        .collect()
}

fn save_file_open(open: &HashMap<String, bool>) {
    remember_value("project_file_open", serde_json::json!(open));
}

/// Each history entry with whether it exited: as the worker says, or, for a
/// machine's, once its process is no longer among the listed agents, which the
/// machine's history may say a few seconds later.
fn machine_entries_exited<'a>(
    recorded: &'a [serde_json::Value],
    listed: &'a [serde_json::Value],
) -> impl Iterator<Item = (&'a serde_json::Value, bool)> {
    recorded.iter().map(move |value| {
        let gone = value["machine"].is_object()
            && !listed
                .iter()
                .any(|agent| agent["process_key"] == value["process_key"]);
        (value, value["exited"] == true || gone)
    })
}

/// Whether a history entry is a live agent in no host pane: one outside tmux,
/// or a machine's, whose `server` names its machine.
fn live_unplaced(entry: &crate::history::Entry) -> bool {
    !entry.exited && (entry.server.is_empty() || crate::machines_ui::is_handle(entry.pid))
}

fn archive_location(
    entry: &crate::history::Entry,
    panes: &[Pane],
    server: &str,
) -> Option<(String, u32)> {
    // A machine conversation is never at a host tab: history lists it.
    if !entry.exited
        || crate::machines_ui::is_handle(entry.pid)
        || entry.project.is_empty()
        || (!entry.server.is_empty() && !crate::history::same_server(&entry.server, server))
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
                && (!pane.agents.is_empty() || !crate::host::is_shell(&pane.command))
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
    Rename(String),
    /// Naming the conversation `key`; empty restores its own title.
    Name {
        key: String,
        input: String,
    },
    Kill {
        deletion: Deletion,
        /// For a machine conversation, the worker's own plan, confirmed with
        /// `delete_history`; `deletion` then only shows it.
        machine_plan: Option<serde_json::Value>,
    },
    Stop(Vec<StopTarget>),
    /// Confirming that `manager` manages the tagged `members`.
    Absorb {
        manager: TeamAgent,
        members: Vec<TeamAgent>,
    },
    /// Confirming that these agents leave their teams, and managers' teams dissolve.
    Release(Vec<TeamAgent>),
    /// Confirming a decision about a project's `muxscope.toml`.
    ProjectFile(crate::project_file_ui::Confirm),
    /// What a project's `muxscope.toml` declares and where it stands, by folder.
    FileInfo(String),
}

/// A live agent to stop, pinned by PID and process start.
#[derive(Clone)]
struct StopTarget {
    provider: Provider,
    pid: u32,
    start: String,
    /// A machine agent's wrapped process key: the worker pins it, not `/proc` here.
    process_key: Option<String>,
    title: String,
    project: String,
    state: State,
}

fn deletion_title(deletion: &Deletion) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    // Terminals close; only conversations are deleted.
    let mut parts = Vec::new();
    if !deletion.targets.is_empty() {
        parts.push(format!(
            "Close {}",
            count(deletion.targets.len(), "terminal", "terminals")
        ));
    }
    if !deletion.entries.is_empty() {
        parts.push(format!(
            "{} {}",
            if parts.is_empty() { "Delete" } else { "delete" },
            count(deletion.entries.len(), "conversation", "conversations")
        ));
    }
    format!("{}?", parts.join(" and "))
}

/// How a confirmation names a planned topic: by its platform's word for it.
fn topic_kind(deletion: &Deletion, topic: &crate::lifecycle::TopicRef) -> &'static str {
    match deletion.place(topic).map(|place| place.platform.as_str()) {
        Some("telegram") => "Telegram topic",
        Some("discord") => "Discord channel",
        Some("app") => "app chat",
        _ => "topic",
    }
}

/// What a carried-out deletion did, and the topics and chats the messaging
/// worker has yet to delete.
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
            "; the messaging worker has yet to delete {}",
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

/// Everything the deletion affects: each terminal, conversation, process,
/// topic, and chat, then what is kept.
/// What a confirmed deletion closes and deletes, in lines `columns` wide.
fn deletion_lines(
    deletion: &Deletion,
    icons: &IconSet,
    panes: &[Pane],
    teams: &Teams,
    columns: usize,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let mut lines = Vec::new();
    if !deletion.targets.is_empty() {
        lines.push(crate::dialog::heading("Closes"));
        for (kind, target) in &deletion.targets {
            // Name terminals as the tree does; exact IDs stay for the rare miss.
            let members: Vec<&Pane> = panes
                .iter()
                .filter(|pane| {
                    pane.server == target.server
                        && match kind {
                            Kind::Session => pane.session == target.target,
                            Kind::Window => {
                                format!("{}:{}", pane.session, pane.window) == target.target
                            }
                            Kind::Pane => pane.location().target == target.target,
                        }
                })
                .collect();
            let (name, detail) = match (kind, members.first()) {
                (Kind::Session, Some(pane)) => (
                    format!("session {}", pane.session_name),
                    format!(
                        "{} pane{}",
                        members.len(),
                        if members.len() == 1 { "" } else { "s" }
                    ),
                ),
                (Kind::Window, Some(pane)) => (
                    format!(
                        "tab {}:{} {}",
                        pane.session_name, pane.window_index, pane.window_name
                    ),
                    format!(
                        "{} pane{}",
                        members.len(),
                        if members.len() == 1 { "" } else { "s" }
                    ),
                ),
                (Kind::Pane, Some(pane)) => {
                    let name = format!(
                        "pane {}:{}.{}",
                        pane.session_name, pane.window_index, pane.index
                    );
                    // The folder keeps its end on the terminal's own line.
                    let used = crate::dialog::width(&name) + crate::dialog::width(&pane.command);
                    let room = columns.saturating_sub(used + 9);
                    let folder = crate::dialog::short_path(&pane.cwd, room);
                    (name, format!("{} · {folder}", pane.command))
                }
                (_, None) => (target.target.clone(), String::new()),
            };
            lines.push(Line::from(vec![
                Span::styled("  ✕ ", Style::default().fg(RED)),
                Span::styled(clean(&name), Style::default().fg(FG)),
                Span::styled(format!("  {}", clean(&detail)), muted),
            ]));
        }
        lines.push(Line::raw(""));
    }
    if !deletion.entries.is_empty() {
        lines.push(crate::dialog::heading("Deletes"));
    }
    for (entry, topics) in &deletion.entries {
        let provider = Provider::parse(&entry.provider);
        let (glyph, color) = icons.provider(provider);
        // Named as the tree names it while it runs; its record can lag.
        let live = panes
            .iter()
            .flat_map(|pane| pane.agents.iter())
            .find(|agent| agent.pid == entry.pid && !agent.title.is_empty());
        let title = clean(&live.map_or_else(|| entry.shown_title(), |agent| agent.title.clone()));
        let conversation = crate::lifecycle::conversation(entry);
        let mut spans = vec![Span::styled(
            format!("  {glyph} "),
            Style::default().fg(color),
        )];
        spans.extend(team_lead(teams, &conversation));
        spans.push(Span::styled(
            // Untitled, as history names it: by its tab, else its provider.
            match (title.is_empty(), entry.tab.is_empty()) {
                (false, _) => title,
                (true, false) => clean(&entry.tab),
                (true, true) => entry.provider.clone(),
            },
            Style::default().fg(FG).bold(),
        ));
        spans.extend(team_trail(teams, &conversation));
        lines.push(Line::from(spans));
        lines.push(Line::styled(
            format!(
                "    {} · {} · {}",
                entry.provider,
                if entry.session_id.is_empty() {
                    "process only"
                } else {
                    &entry.session_id
                },
                process_label(entry.pid, None)
            ),
            muted,
        ));
        if topics.is_empty() {
            lines.push(Line::styled("    no topic or chat", muted));
        }
        for topic in topics {
            let kind = topic_kind(deletion, topic);
            // Telegram topics keep their exact IDs; channels and chats show their names.
            let (name, place) = match deletion.place(topic) {
                Some(place) if place.platform != "telegram" && !place.name.is_empty() => {
                    (clean(&place.name), String::new())
                }
                _ => (
                    topic
                        .destination
                        .thread
                        .clone()
                        .unwrap_or_else(|| "(none)".into()),
                    format!(" in chat {}", topic.destination.channel),
                ),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("    {kind} {name}"), Style::default().fg(YELLOW)),
                Span::styled(place, muted),
                Span::styled(" with all its messages", Style::default().fg(YELLOW)),
            ]));
        }
        lines.push(Line::raw(""));
    }
    let mut kept = Vec::new();
    if !deletion.targets.is_empty() {
        kept.push("Processes in these terminals stop.");
    }
    if !deletion.entries.is_empty() {
        kept.push("Conversation files stay on disk.");
    }
    if deletion
        .entries
        .iter()
        .any(|(_, topics)| !topics.is_empty())
    {
        kept.push("Topic and chat cleanup finishes once the messaging worker runs.");
    }
    lines.push(Line::styled(kept.join(" "), muted));
    lines
}

struct App {
    panes: Vec<Pane>,
    /// Agents that no tmux pane holds.
    unplaced: Vec<Discovered>,
    /// Set once a desktop window was raised in place of a tmux target.
    close: bool,
    schedules: Vec<crate::scheduling::Record>,
    schedule_runs: Vec<crate::scheduling::Run>,
    scheduler_running: bool,
    schedule_manager: Option<crate::scheduling_ui::Manager>,
    /// Stop results arrive here while agents shut down.
    stopping: Option<mpsc::Receiver<(bool, String)>>,
    /// Who manages whom, as the worker lists it.
    teams: Teams,
    /// A team change's outcome arrives here.
    team_change: Option<mpsc::Receiver<TeamOutcome>>,
    /// A mute's outcome arrives here.
    muting: Option<mpsc::Receiver<MuteOutcome>>,
    /// A keep's outcome arrives here.
    keeping: Option<mpsc::Receiver<KeepOutcome>>,
    /// A completed action's outcome, shown in the footer until the next key.
    notice: String,
    /// A completed action's caveat, such as a manager that was not told.
    warning: String,
    /// Why the worker, which the chooser's actions go through, is unavailable.
    worker_error: Option<String>,
    hub: crate::tasks_ui::Hub,
    hub_refresh: Option<mpsc::SyncSender<()>>,
    tasks_screen: Option<crate::tasks_ui::Screen>,
    overview: Option<crate::overview_ui::Screen>,
    launch_dialog: Option<crate::launch_ui::Dialog>,
    /// A manager's "Team model & effort".
    team_dialog: Option<crate::launch_ui::TeamDialog>,
    session_dialog: Option<crate::session_ui::Dialog>,
    launched_target: Option<TerminalRef>,
    // The project the chooser was opened from keeps its header even without agents.
    origin_project: Option<String>,
    server: String,
    history: Vec<crate::history::Entry>,
    deleted_history: HashSet<(String, String, u32, String)>,
    history_rows: Vec<usize>,
    history_selected: usize,
    history_offset: usize,
    history_height: usize,
    history_area: Rect,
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
    /// The search matched only rows the view or the needs-you filter hides.
    hidden_matches: bool,
    reverse: bool,
    mode: Mode,
    help_scroll: u16,
    help_max_scroll: u16,
    icons: IconSet,
    large_icons: [Option<LargeIcon>; 2],
    config: Config,
    error: String,
    preview: Option<Preview>,
    interaction: Option<Pin>,
    preview_error: String,
    preview_scroll: Scroll,
    preview_area: Rect,
    preview_pane: Option<TerminalRef>,
    /// The previewed machine agent's handle on the chooser's connection.
    /// A machine agent's screen, captured off this thread.
    machine_screens: Option<crate::machines_ui::Screens>,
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
    unplaced: &'a [Discovered],
) -> impl Iterator<Item = &'a crate::codex::Agent> + 'a {
    row.members
        .iter()
        .flat_map(|i| panes[*i].agents.iter())
        .chain(row.agents.iter().map(|i| &unplaced[*i].agent))
}

fn states<'a>(
    row: &'a Row,
    panes: &'a [Pane],
    unplaced: &'a [Discovered],
) -> impl Iterator<Item = State> + 'a {
    row_agents(row, panes, unplaced).map(|a| a.state)
}

/// The states a project's counts list, most urgent first.
const STATES: [State; 5] = [
    State::Approval,
    State::Input,
    State::Running,
    State::Idle,
    State::Unknown,
];

fn color(state: State) -> Color {
    match state {
        State::Running => GREEN,
        State::Input => YELLOW,
        State::Approval => RED,
        State::Idle => BLUE,
        State::Unknown => MUTED,
    }
}

fn provider_span(
    provider: Provider,
    icons: &IconSet,
    large: &[Option<LargeIcon>; 2],
) -> Span<'static> {
    let large_icon = match provider {
        Provider::Codex => large[0].as_ref(),
        Provider::Omp => large[1].as_ref(),
        _ => None,
    };
    large_icon.map(LargeIcon::span).unwrap_or_else(|| {
        let (badge, color) = icons.provider(provider);
        Span::styled(format!("{badge} "), color)
    })
}

/// How a confirmation names a process: by PID, or a machine agent by its
/// machine, since the chooser's handle for it is no PID.
fn process_label(pid: u32, process_key: Option<&str>) -> String {
    if !crate::machines_ui::is_handle(pid) {
        return format!("PID {pid}");
    }
    match process_key.and_then(crate::machines_ui::machine_of) {
        Some((name, None)) => format!("in machine {name}"),
        Some((name, Some(person))) => format!("in {person}'s machine {name}"),
        None => "in a machine".into(),
    }
}

/// Why the preview's terminal key does nothing on a machine agent.
fn machine_typing(keys: &crate::keys::Keys) -> String {
    format!(
        "Typing in the preview is not in machines yet; {} opens the agent.",
        keys.label(Action::Confirm)
    )
}

/// A machine's badge.
const MACHINE: Color = Color::Rgb(137, 220, 235);

/// The icon a machine agent shows in place of its state while its machine
/// cannot be reached: stopped, or unreachable (its link or runtime down).
fn machine_state(machine: &crate::machines_ui::MachineAgent) -> Option<Icon> {
    match machine.state {
        muxscope_protocol::MachineState::Running => None,
        muxscope_protocol::MachineState::Stopped => Some(Icon::Stopped),
        muxscope_protocol::MachineState::Unreachable
        | muxscope_protocol::MachineState::Unavailable => Some(Icon::Unreachable),
    }
}

/// A share's marks.
const SHARED: Color = Color::Rgb(245, 194, 231);

/// What a machine agent's preview header says of its shares, after its
/// title: who shares it, with this person's role; or who this person shares
/// it with.
fn share_line(machine: &crate::machines_ui::MachineAgent, icons: &IconSet) -> String {
    if let Some(shared) = &machine.shared {
        let role = match shared.role {
            muxscope_protocol::ShareRole::Viewer => "viewer",
            muxscope_protocol::ShareRole::Collaborator => "collaborator",
        };
        return format!(
            "  {} shared by {} · {role}",
            icons.get(Icon::Received),
            shared.by
        );
    }
    if machine.shares.is_empty() {
        return String::new();
    }
    format!(
        "  {} shared with {}",
        icons.get(Icon::Given),
        machine.shares.join(", ")
    )
}

/// The share marks of what `machines` lists: `⇄` when another person shares
/// any of it, and the given-share glyph with how many people see it.
fn share_spans<'a>(
    machines: impl IntoIterator<Item = &'a crate::machines_ui::MachineAgent>,
    icons: &IconSet,
) -> Vec<Span<'static>> {
    let (mut received, mut people) = (false, std::collections::BTreeSet::new());
    for machine in machines {
        received |= machine.shared.is_some();
        people.extend(machine.shares.iter().cloned());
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

/// The role this person has on a received project's entries: a collaborator
/// when any lets them drive it.
fn received_role<'a>(
    machines: impl IntoIterator<Item = &'a crate::machines_ui::MachineAgent>,
) -> Option<&'static str> {
    let roles: Vec<_> = machines
        .into_iter()
        .filter_map(|machine| machine.shared.as_ref().map(|shared| shared.role))
        .collect();
    (!roles.is_empty()).then(|| {
        if roles.contains(&muxscope_protocol::ShareRole::Collaborator) {
            "collaborator"
        } else {
            "viewer"
        }
    })
}

/// An agent's state icon, dimmed to its machine's state when that is down.
fn state_span(
    agent: &crate::codex::Agent,
    icons: &IconSet,
    machines: &crate::machines_ui::Machines,
    count: &str,
) -> Span<'static> {
    match machines.get(&agent.pid).and_then(machine_state) {
        Some(icon) => Span::styled(format!("{}{count} ", icons.get(icon)), MUTED),
        None => Span::styled(
            format!("{}{count} ", icons.state(agent.state)),
            color(agent.state),
        ),
    }
}

fn summary(
    row: &Row,
    panes: &[Pane],
    unplaced: &[Discovered],
    machines: &crate::machines_ui::Machines,
    icons: &IconSet,
    large: &[Option<LargeIcon>; 2],
) -> Line<'static> {
    let machine_badge = row
        .agents
        .iter()
        .any(|i| machines.contains_key(&unplaced[*i].agent.pid))
        .then(|| Span::styled(format!("{} ", icons.get(Icon::Machine)), MACHINE));
    let shares = share_spans(
        row.agents
            .iter()
            .filter_map(|i| machines.get(&unplaced[*i].agent.pid)),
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
                Span::styled(format!("{} ", icons.state(agent.state)), color(agent.state))
            }));
        }
        spans.extend(
            row.agents
                .iter()
                .map(|i| state_span(&unplaced[*i].agent, icons, machines, "")),
        );
        // The project runs agents in its machine.
        spans.extend(machine_badge);
        spans.extend(shares);
        // A received project says this person's role on it.
        if let Some(role) = received_role(
            row.agents
                .iter()
                .filter_map(|i| machines.get(&unplaced[*i].agent.pid)),
        ) {
            spans.push(Span::styled(format!("{role} "), SHARED));
        }
        return Line::from(spans);
    }
    let mut spans = Vec::new();
    for provider in Provider::ALL {
        let agents: Vec<_> = row_agents(row, panes, unplaced)
            .filter(|a| a.provider == provider)
            .collect();
        if agents.is_empty() {
            continue;
        }
        spans.push(provider_span(provider, icons, large));
        spans.extend(machine_badge.clone());
        spans.extend(shares.iter().cloned());
        // A machine agent whose machine is down shows that, not its last state.
        let (down, agents): (Vec<_>, Vec<_>) = agents
            .into_iter()
            .partition(|a| machines.get(&a.pid).and_then(machine_state).is_some());
        spans.extend(
            down.iter()
                .map(|agent| state_span(agent, icons, machines, "")),
        );
        for state in [
            State::Approval,
            State::Input,
            State::Running,
            State::Idle,
            State::Unknown,
        ] {
            let count = agents.iter().filter(|a| a.state == state).count();
            if count == 0 {
                continue;
            }
            let count = if count > 1 {
                format!(" {count}")
            } else {
                String::new()
            };
            spans.push(Span::styled(
                format!("{}{count} ", icons.state(state)),
                color(state),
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

fn titles<'a>(agents: impl Iterator<Item = &'a crate::codex::Agent>) -> String {
    let mut seen = HashSet::new();
    agents
        .map(|a| a.title.as_str())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Raise the Hyprland window of the terminal that runs `pid`.
pub(crate) fn focus_desktop(pid: u32) -> Result<()> {
    use muxscope_ui_common::desktop;
    let windows: Vec<desktop::Window> = desktop::query(None, &["-j", "clients"])
        .context("Only a Hyprland desktop can switch to it")?;
    let window = windows
        .iter()
        .filter(|window| window.pid > 1)
        .find(|window| desktop::descendant(pid, window.pid))
        .context("No desktop window holds its terminal")?;
    let status = std::process::Command::new("hyprctl")
        .args(["dispatch", "focuswindow", &format!("pid:{}", window.pid)])
        .stdout(std::process::Stdio::null())
        .status()?;
    anyhow::ensure!(status.success(), "Hyprland did not focus its window");
    Ok(())
}

/// `text` in `columns`, ending in an ellipsis when cut.
fn fit(text: &str, columns: u16) -> String {
    crate::dialog::head(text, usize::from(columns))
}

/// A list's scroll that keeps `selected` among its `height` shown rows.
fn scrolled(offset: usize, height: usize, len: usize, selected: usize) -> usize {
    let mut offset = offset.min(selected);
    if selected >= offset + height {
        offset = selected.saturating_sub(height.saturating_sub(1));
    }
    offset.min(len.saturating_sub(height))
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
            teams: Teams::default(),
            team_change: None,
            muting: None,
            keeping: None,
            notice: String::new(),
            warning: String::new(),
            worker_error: None,
            hub: crate::tasks_ui::Hub::Off,
            hub_refresh: None,
            tasks_screen: None,
            overview: None,
            launch_dialog: None,
            team_dialog: None,
            session_dialog: None,
            launched_target: None,
            origin_project: None,
            server: String::new(),
            history: vec![],
            deleted_history: HashSet::new(),
            history_rows: vec![],
            history_selected: 0,
            history_offset: 0,
            history_height: 20,
            history_area: Rect::default(),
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
            agent_filter: config.view,
            attention_only: false,
            hide_exited: false,
            hidden_matches: false,
            reverse: false,
            mode: Mode::Normal,
            help_scroll: 0,
            help_max_scroll: 0,
            icons: IconSet::detect(config.icons),
            large_icons: [None, None],
            config,
            error: String::new(),
            preview: None,
            interaction: None,
            preview_error: String::new(),
            preview_scroll: Scroll::default(),
            preview_area: Rect::default(),
            preview_pane: None,
            machine_screens: None,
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

    fn focus_master(&mut self) {
        // A dispatched mutation is not cancellable: keep its receiver and
        // no-retry UI until the worker returns, just like the dialogs' Cancel.
        if self
            .session_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.busy())
            || self
                .launch_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy())
            || self
                .team_dialog
                .as_ref()
                .is_some_and(|dialog| dialog.busy())
            || self
                .schedule_manager
                .as_ref()
                .is_some_and(|manager| manager.busy())
            || self
                .tasks_screen
                .as_ref()
                .is_some_and(|screen| screen.busy())
        {
            return;
        }
        // This navigation action must never submit a dialog or reach a terminal.
        self.mode = Mode::Normal;
        self.interaction = None;
        self.session_dialog = None;
        self.launch_dialog = None;
        self.team_dialog = None;
        self.schedule_manager = None;
        self.tasks_screen = None;
        self.overview = None;
        self.launched_target = None;
        self.query.clear();
        self.agent_filter = View::All;
        self.attention_only = false;
        self.rebuild();
        let master = &self.config.master.project;
        let agent = self
            .panes
            .iter()
            .position(|pane| !pane.dead && !pane.agents.is_empty() && pane.project() == master);
        if let Some(index) = agent
            && self.reveal(index)
        {
            self.focus = Focus::Tree;
            self.error.clear();
        } else if let Some(index) = self
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == self.config.master.project)
        {
            self.expanded.insert(self.rows[index].key.clone(), true);
            self.rebuild();
            self.focus = Focus::Tree;
            self.selected = index;
            self.error = "The Master agent is not running.".into();
            self.keep_visible();
        } else {
            self.error = format!(
                "Master project {:?} is not available.",
                self.config.master.project
            );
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

    fn selected_history(&self) -> Option<&crate::history::Entry> {
        self.history_rows
            .get(self.history_selected)
            .map(|i| &self.history[*i])
    }

    fn selected_entry(&self) -> Option<&crate::history::Entry> {
        if self.focus == Focus::History {
            self.selected_history()
        } else {
            self.rows
                .get(self.selected)
                .and_then(|row| row.archive)
                .and_then(|index| self.history.get(index))
        }
    }

    fn remove_history(&mut self, entry: &crate::history::Entry) {
        let key = entry.agent_key();
        self.deleted_history.insert(key.clone());
        self.history.retain(|entry| entry.agent_key() != key);
        self.rebuild();
    }

    /// The conversation renaming the selected row names, by key, and its title
    /// now: a history entry, or the one agent a tab or pane row shows.
    fn name_subject(&self) -> Option<(String, String)> {
        if let Some(entry) = self.selected_entry() {
            return Some((self.conversation(entry), entry.shown_title()));
        }
        let row = self.rows.get(self.selected)?;
        if row.kind == Kind::Session {
            return None;
        }
        let mut agents = row
            .members
            .iter()
            .flat_map(|&member| &self.panes[member].agents)
            .chain(row.agents.iter().map(|&index| &self.unplaced[index].agent));
        let agent = agents.next()?;
        if agents.next().is_some() {
            return None;
        }
        let key = match self.machine(agent.pid) {
            Some(_) => self.teams.key(agent)?.to_owned(),
            None => crate::names::key(agent.provider, agent.pid, &agent.session_id),
        };
        Some((key, agent.title.clone()))
    }

    /// Whether a project row has a machine's agents or conversations.
    fn row_has_machine(&self, row: &Row) -> bool {
        self.row_machines(row).next().is_some()
    }

    /// A row's machine agents and, for a project row, its machine conversations.
    fn row_machines<'a>(
        &'a self,
        row: &'a Row,
    ) -> impl Iterator<Item = &'a crate::machines_ui::MachineAgent> + 'a {
        row.agents
            .iter()
            .filter_map(|&index| self.machine(self.unplaced[index].agent.pid))
            .chain(
                self.teams.machines.values().filter(move |machine| {
                    row.kind == Kind::Session && machine.project == row.label
                }),
            )
    }

    /// A history entry's conversation key: a machine's as the worker lists it.
    fn conversation(&self, entry: &crate::history::Entry) -> String {
        match self.machine(entry.pid) {
            Some(machine) => machine.conversation_key.clone(),
            None => crate::lifecycle::conversation(entry),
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
        if let Some(entry) = self.selected_entry() {
            return Some((entry.project.clone(), entry.cwd.clone()));
        }
        if let Some(pane) = self.selected_pane() {
            return Some((pane.project().to_owned(), pane.cwd.clone()));
        }
        let mut row = self.rows.get(self.selected)?;
        loop {
            if let Some(&index) = row.agents.first() {
                let agent = &self.unplaced[index].agent;
                return Some((self.unplaced_project(agent), agent.cwd.clone()));
            }
            if let Some(pane) = row.pane.and_then(|index| self.panes.get(index)) {
                return Some((pane.project().to_owned(), pane.cwd.clone()));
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
            let parent = row.parent.as_deref()?;
            row = self.rows.iter().find(|candidate| candidate.key == parent)?;
        }
    }

    /// Where a new session starts: the selection's folder, unless that is a
    /// machine's: a machine conversation's folder is inside it, and a host
    /// pane may be in its clone, whose hooks and git config are the machine's.
    fn session_cwd(&self) -> Option<String> {
        self.selected_entry()
            .filter(|entry| !crate::machines_ui::is_handle(entry.pid))
            .map(|entry| entry.cwd.as_str())
            .or_else(|| self.selected_pane().map(|pane| pane.cwd.as_str()))
            .filter(|cwd| !cwd.is_empty() && crate::machines_ui::host_cwd(cwd).is_ok())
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

    /// The machine agent or conversation `pid` names, when it is a handle.
    fn machine(&self, pid: u32) -> Option<&crate::machines_ui::MachineAgent> {
        self.teams.machines.get(&pid)
    }

    /// The project an agent outside tmux is listed under: its git project, or
    /// a machine agent's host project, since its folder is the machine's clone.
    fn unplaced_project(&self, agent: &crate::codex::Agent) -> String {
        match self.machine(agent.pid) {
            Some(machine) => machine.project.clone(),
            None => crate::codex::project(&agent.cwd),
        }
    }

    /// The received agent, conversation, or project the selection is, with
    /// whether it is a live agent.
    fn selected_received(&self) -> Option<(&crate::machines_ui::MachineAgent, bool)> {
        if let Some(entry) = self.selected_entry() {
            return self
                .machine(entry.pid)
                .filter(|machine| machine.shared.is_some())
                .map(|machine| (machine, !entry.exited));
        }
        if let Some(found) = self.selected_hostless() {
            return self
                .machine(found.agent.pid)
                .filter(|machine| machine.shared.is_some())
                .map(|machine| (machine, true));
        }
        let row = self
            .rows
            .get(self.selected)
            .filter(|_| self.focus == Focus::Tree)?;
        if row.kind != Kind::Session {
            return None;
        }
        self.row_machines(row)
            .find(|machine| machine.shared.is_some())
            .map(|machine| (machine, false))
    }

    /// The tagged rows' received agents.
    fn tagged_received(&self) -> Option<&crate::machines_ui::MachineAgent> {
        self.rows
            .iter()
            .filter(|row| self.tags.contains(&row.key))
            .filter_map(|row| row.hostless())
            .filter_map(|index| self.machine(self.unplaced[index].agent.pid))
            .find(|machine| machine.shared.is_some())
    }

    /// Why `action` does nothing on what another person shares with this one,
    /// said before anything is sent: what a share never allows, and what this
    /// person's role does not. The sharer's worker checks again, and decides.
    fn share_refusal(&self, action: Action) -> Option<String> {
        let tagged = matches!(
            action,
            Action::CloseTagged | Action::Stop | Action::Keep | Action::Absorb | Action::Release
        )
        .then(|| self.tagged_received())
        .flatten();
        let (machine, live) = match self.selected_received() {
            Some(found) => found,
            None => (tagged?, true),
        };
        let shared = machine.shared.as_ref()?;
        let by = clean(&shared.by);
        let unreachable = shared.state == muxscope_protocol::SharedState::Unreachable;
        let viewer = !machine.collaborator();
        Some(match action {
            Action::Close | Action::CloseTagged | Action::Stop => format!(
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
            Action::NewAgent => {
                let project_share = self.teams.machines.values().any(|other| {
                    other.project == machine.project
                        && other.shared.as_ref().is_some_and(|other| {
                            other.kind == muxscope_protocol::ShareKind::Project
                                && other.role == muxscope_protocol::ShareRole::Collaborator
                        })
                });
                if unreachable {
                    format!("{by}'s Muxscope is not reachable.")
                } else if viewer {
                    format!("A viewer cannot start agents in {by}'s project.")
                } else if !project_share {
                    format!("Only a project share lets you start agents in {by}'s project.")
                } else {
                    return None;
                }
            }
            Action::Confirm if live => format!(
                "{by}'s agents run on their computer: the preview shows its screen, and the apps open its chat."
            ),
            Action::Confirm if self.selected_entry().is_none() => {
                format!("{by}'s project has no session here; its agents are listed beneath it.")
            }
            Action::Confirm if unreachable => format!("{by}'s Muxscope is not reachable."),
            Action::Confirm if viewer => {
                format!("A viewer cannot resume {by}'s conversations.")
            }
            _ => return None,
        })
    }

    /// The selected live machine agent, in either view.
    fn selected_machine(&self) -> Option<&crate::machines_ui::MachineAgent> {
        self.selected_hostless()
            .and_then(|found| self.machine(found.agent.pid))
    }

    /// The selected agent that runs outside tmux, in either view.
    fn selected_hostless(&self) -> Option<&Discovered> {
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
                    found.agent.pid == entry.pid && found.agent.provider.as_str() == entry.provider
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

    fn open_selected(&mut self, hosts: &Hosts) -> Option<TerminalRef> {
        // A project opens into its agents; one with none opens its session.
        if self.opens_agents() {
            self.enter_agents();
            return None;
        }
        if let Some(refusal) = self.share_refusal(Action::Confirm) {
            self.error = refusal;
            return None;
        }
        // A collaborator resumes a shared conversation in its sharer's machine.
        if let Some(entry) = self.selected_entry().filter(|entry| entry.exited)
            && let Some(shared) = self.machine(entry.pid).and_then(|m| m.shared.clone())
        {
            if let Err(error) = resume_shared(hosts.socket(), entry) {
                self.error = crate::machines_ui::refusal(&format!("{error:#}")).to_owned();
                return None;
            }
            self.notice = format!(
                "Resumed in {}'s machine; it is listed here once it starts.",
                clean(&shared.by)
            );
            return None;
        }
        let hostless = match self.focus {
            Focus::Tree => self
                .rows
                .get(self.selected)
                .and_then(Row::hostless)
                .map(|index| self.unplaced[index].agent.pid),
            Focus::History => self
                .selected_history()
                .filter(|entry| live_unplaced(entry))
                .map(|entry| entry.pid),
        };
        if let Some(machine) = hostless.and_then(|pid| self.machine(pid)) {
            // The worker selects it inside its machine; tmux shows the attach pane.
            match crate::machines_ui::focus(hosts.socket(), &self.server, &machine.process_key) {
                Ok(target) => return Some(target),
                Err(error) => self.error = format!("{error:#}"),
            }
            return None;
        }
        if let Some(pid) = hostless {
            match focus_desktop(pid) {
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
            self.open_schedules(hosts.socket());
            return None;
        }
        // A declared agent not running yet starts through its file.
        if self.focus == Focus::Tree && self.start_declared(hosts.socket()) {
            return None;
        }
        let result = if let Some(entry) = self.selected_entry().filter(|entry| entry.exited) {
            restore(hosts.socket(), &self.server, entry)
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
                    Some(crate::history::Entry {
                        project: row.label.clone(),
                        cwd: pane.cwd.clone(),
                        boot: muxscope_ui_common::process::boot_id().to_owned(),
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
                    })
                })?;
            crate::navigation::open_project(hosts, &entry)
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

    /// The pane that shows `pid` as pane `id`, while that agent is still in it.
    fn agent_pane(&self, id: &str, pid: u32) -> Option<&Pane> {
        self.panes
            .iter()
            .find(|candidate| candidate.id == id && candidate.agents.iter().any(|a| a.pid == pid))
    }

    /// The overview's windows on screen, by pane, with where to capture them.
    fn overview_panes(&self) -> Vec<(String, TerminalRef)> {
        self.overview
            .as_ref()
            .map(crate::overview_ui::Screen::on_screen)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(id, pid)| Some((id.clone(), self.agent_pane(&id, pid)?.location())))
            .collect()
    }

    /// Types into the overview's selected window's terminal, pinned to its
    /// process as the tree's preview does.
    fn overview_type(&mut self) {
        let Some(pane) = self
            .overview
            .as_ref()
            .and_then(crate::overview_ui::Screen::typing_target)
            .and_then(|(id, pid)| self.agent_pane(&id, pid))
            .cloned()
        else {
            self.error = "Select a window whose agent runs in a tmux pane.".into();
            return;
        };
        match crate::host::pinned(&pane) {
            Ok(target) => {
                self.interaction = Some(target);
                self.preview_scroll = Scroll::default();
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// The ended conversation in the history whose conversation key the
    /// board names.
    fn ended_history(&self, key: &str) -> Option<usize> {
        self.history
            .iter()
            .position(|entry| entry.exited && !key.is_empty() && self.conversation(entry) == key)
    }

    /// The tree's close for an ended conversation the overview names: its
    /// deletion from the history, confirmed as there. Nothing else acts on
    /// an ended conversation.
    fn overview_ended(
        &mut self,
        action: Action,
        found: Option<crate::history::Entry>,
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
        if let Some(shared) = self.machine(found.pid).and_then(|m| m.shared.as_ref()) {
            self.error = format!(
                "{} stops and deletes their own agents; you can leave the share in the apps.",
                clean(&shared.by)
            );
            return;
        }
        if self.machine(found.pid).is_some() {
            return self.delete_machine_conversation(&found, socket);
        }
        match Deletion::new(&self.server, Vec::new(), &self.panes, vec![found]) {
            Ok(deletion) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    machine_plan: None,
                };
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// Asks to delete an exited machine conversation as the worker plans it:
    /// its entry in the machine, with the topics and chats bound to it here.
    fn delete_machine_conversation(
        &mut self,
        entry: &crate::history::Entry,
        socket: &std::path::Path,
    ) {
        let Some(machine) = self.machine(entry.pid) else {
            return;
        };
        let planned = crate::machines_ui::plan_deletion(socket, &machine.process_key)
            .and_then(|planned| machine_deletion(&planned, entry));
        match planned {
            Ok((deletion, plan)) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    machine_plan: Some(plan),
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
        entry: crate::overview_ui::Entry,
        socket: &std::path::Path,
    ) {
        if let crate::overview_ui::Entry::Ended(key) = &entry {
            let found = self
                .ended_history(key)
                .map(|index| self.history[index].clone());
            return self.overview_ended(action, found, socket);
        }
        let crate::overview_ui::Entry::Agent {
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
                .position(|found| found.agent.pid == pid)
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
            Action::Mute => self.toggle_mute(socket, false),
            Action::Keep => self.toggle_keep(socket, false),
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
        entry: crate::overview_ui::Entry,
        hosts: &Hosts,
    ) -> Option<TerminalRef> {
        use crate::overview_ui::Entry;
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
                        return self.open_selected(hosts);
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
                    return self.open_selected(hosts);
                }
                self.offer_restore(row);
                None
            }
            // An ended agent on the board, by its conversation.
            Entry::Ended(key) => {
                self.overview = None;
                if self.hide_exited {
                    self.hide_exited = false;
                    self.rebuild();
                }
                let found = self.ended_history(&key);
                let row = self
                    .history_rows
                    .iter()
                    .position(|index| Some(*index) == found);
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
                            hosts.socket(),
                        ));
                    }
                    None => self.error = format!("Schedule {id} no longer exists."),
                }
                None
            }
            // A project file: its row selected, and its info open.
            Entry::ProjectFile(folder) => {
                self.overview = None;
                self.focus = Focus::Tree;
                let project = self
                    .teams
                    .files
                    .iter()
                    .find(|file| file.folder == folder)
                    .and_then(|file| {
                        self.rows
                            .iter()
                            .find(|row| row.kind == Kind::Session && row.label == file.project)
                    })
                    .map(|row| row.key.clone());
                if let Some(project) = project {
                    self.expanded.insert(project, true);
                    self.rebuild();
                }
                let key = crate::project_file_ui::file_row_key(&folder);
                if let Some(row) = self.rows.iter().position(|row| row.key == key) {
                    self.selected = row;
                    self.keep_visible();
                }
                self.help_scroll = 0;
                self.mode = Mode::FileInfo(folder);
                None
            }
            Entry::Task(id) => {
                self.open_tasks(hosts.socket(), false);
                if let Some(screen) = &mut self.tasks_screen {
                    screen.select_task(&id);
                }
                None
            }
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
        let mut seed = crate::scheduling::Schedule {
            hub: None,
            source: None,
            id: String::new(),
            cron: Some("0 9 * * *".into()),
            at: None,
            timezone: crate::scheduling::local_zone(),
            enabled: true,
            provider: crate::harnesses::default_provider().to_string(),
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
            self.error = "Personal tasks need [personal_hub] enabled and the chooser on the Master's tmux socket.".into();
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

    fn update_history(&mut self, mut entries: Vec<crate::history::Entry>) {
        let key = self.selected_history().map(|e| e.agent_key());
        entries.retain(|entry| !self.deleted_history.contains(&entry.agent_key()));
        let order: HashMap<_, _> = self
            .history
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.agent_key(), index))
            .collect();
        // Preserve this chooser's row order while refreshing live data. Stable
        // sorting appends new agents in the order supplied by the latest scan.
        entries.sort_by_key(|entry| order.get(&entry.agent_key()).copied().unwrap_or(usize::MAX));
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

    fn history_label(&self, entry: &crate::history::Entry, compact: bool) -> String {
        let (place, name, tail) = self.history_parts(entry, compact);
        format!("{place}{name}{tail}")
    }

    /// A history row's label as its place, its name, and what follows it.
    fn history_parts(
        &self,
        entry: &crate::history::Entry,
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
                format!("{}:{} ", pane.project(), pane.window_index)
            } else {
                format!("{} / {}: ", pane.project(), pane.window_index)
            };
            (place, title.to_owned(), String::new())
        } else if let Some(found) = self.unplaced.iter().find(|found| {
            live_unplaced(entry)
                && found.agent.pid == entry.pid
                && found.agent.provider.as_str() == entry.provider
        }) {
            let title = if found.agent.title.is_empty() {
                found.agent.provider.as_str()
            } else {
                &found.agent.title
            };
            let place = if compact {
                format!("{} ", entry.project)
            } else {
                format!("{} / ", entry.project)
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
                (entry.project.as_str(), &entry.tab)
            };
            let recorded = entry.shown_title();
            let title = if !recorded.is_empty() {
                &recorded
            } else if !title.is_empty() {
                title
            } else {
                // Outside tmux there is no tab to name it by.
                Provider::parse(&entry.provider)
                    .map(crate::dialog::provider_name)
                    .unwrap_or(&entry.provider)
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

    fn rebuild_history(&mut self) {
        let query = self.query.to_lowercase();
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
                if !self
                    .agent_filter
                    .matches_provider(Provider::parse(&entry.provider))
                {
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
                .to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .map(|(i, _)| i)
            .collect();
        self.history_selected = self
            .history_selected
            .min(self.history_rows.len().saturating_sub(1));
    }

    /// The projects view: the projects in one list, and the selected
    /// project's agents, as the tree shows them, in another.
    fn projects_view(&self) -> bool {
        self.config.layout.projects()
    }

    /// What the mute key does to the selection, for the footer.
    fn mute_hint(&self) -> &'static str {
        let agents = self.selected_team_agents();
        if !agents.is_empty()
            && agents
                .iter()
                .all(|agent| self.teams.muted.contains(&agent.key))
        {
            "unmute"
        } else {
            "mute"
        }
    }

    /// What the keep key does to the selection, for the footer.
    fn keep_hint(&self) -> &'static str {
        let agents = self.selected_team_agents();
        if !agents.is_empty()
            && agents
                .iter()
                .all(|agent| self.teams.kept.contains(&agent.key))
        {
            "unkeep"
        } else {
            "keep"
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

    /// A project's rows in the projects view: its schedules, then its live
    /// agents, most recently active first, then its other tabs, then its
    /// exited conversations, most recently active first. Each row keeps the
    /// rows beneath it.
    fn by_recency(&self, rows: Vec<Row>, session: &str) -> Vec<Row> {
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
            if let Some(i) = STATES.iter().position(|state| *state == agent.state) {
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

    /// Searches the list the selection is in. In the projects view that is
    /// the projects, by name, or one project's agents; a search begun in the
    /// other list starts afresh.
    fn begin_search(&mut self) {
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
    fn leave_agents(&mut self) -> bool {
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
    fn enter_agents(&mut self) {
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

    /// Select the focused list's `index`th row.
    fn select_position(&mut self, index: usize) {
        if self.focus == Focus::History {
            self.history_selected = index.min(self.history_rows.len().saturating_sub(1));
        } else {
            let rows = self.list_rows(self.list_panel());
            if let Some(row) = rows.get(index).or(rows.last()) {
                self.selected = *row;
            }
        }
        self.keep_visible();
    }

    fn draw_history(&mut self, frame: &mut Frame, area: Rect, compact: bool) {
        let active = self.focus == Focus::History && self.interaction.is_none();
        let block = Block::default()
            .borders(if compact { Borders::TOP } else { Borders::ALL })
            .border_style(Style::default().fg(if active { BLUE } else { Color::Rgb(69, 71, 90) }))
            .title(if compact {
                " History ".to_owned()
            } else {
                format!(
                    " Activity history  {}/{} · {} switch ",
                    self.history_selected + usize::from(!self.history_rows.is_empty()),
                    self.history_rows.len(),
                    self.config.keys.label(Action::FocusHistory)
                )
            });
        self.history_area = block.inner(area);
        self.history_height = self.history_area.height as usize;
        self.keep_visible();
        frame.render_widget(block, area);
        let hints = self.jump_hints();
        let now = chrono::Utc::now().timestamp_millis();
        // Each row's marks: machine, shares, muted, kept. They fill one column as wide as
        // the most any shown row has, so ages and titles line up.
        let marks = |entry: &crate::history::Entry| {
            let conversation = self.conversation(entry);
            let mut marks = Vec::new();
            if let Some(machine) = self.machine(entry.pid) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Machine)),
                    MACHINE,
                ));
                marks.extend(share_spans([machine], &self.icons));
            }
            if self.teams.muted.contains(&conversation) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Muted)),
                    MUTED,
                ));
            }
            if self.entry_kept(entry) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Kept)),
                    KEPT,
                ));
            }
            if let Some(mark) = self.teams.declared.get(&conversation) {
                marks.push(Span::styled(
                    self.declared_badges(&mark.state, mark.reason.as_deref()),
                    MUTED,
                ));
            }
            marks
        };
        let shown: Vec<usize> = self
            .history_rows
            .iter()
            .skip(self.history_offset)
            .take(self.history_height)
            .copied()
            .collect();
        let marks_width = shown
            .iter()
            .map(|index| Line::from(marks(&self.history[*index])).width())
            .max()
            .unwrap_or(0);
        for (visible, index) in shown.iter().enumerate() {
            let row = self.history_offset + visible;
            let entry = &self.history[*index];
            let selected = active && row == self.history_selected;
            let style = if selected {
                Style::default().bg(Color::Rgb(49, 50, 68)).fg(FG).bold()
            } else {
                Style::default().fg(FG)
            };
            let rect = Rect::new(
                self.history_area.x,
                self.history_area.y + visible as u16,
                self.history_area.width,
                1,
            );
            let seconds = (now - entry.updated_ms).max(0) / 1000;
            let age = if entry.updated_ms <= 0 {
                String::new()
            } else if seconds < 60 {
                format!("{seconds}s")
            } else if seconds < 3600 {
                format!("{}m", seconds / 60)
            } else if seconds < 86400 {
                format!("{}h", seconds / 3600)
            } else {
                format!("{}d", seconds / 86400)
            };
            let detail = if entry.activity() == crate::history::Activity::Approval {
                entry
                    .detail
                    .strip_prefix("Permission: ")
                    .filter(|s| !s.is_empty())
                    .map(|tool| format!(" · {tool}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let marker = if selected {
                self.icons.get(Icon::Selected)
            } else {
                " "
            };
            let hint = if active {
                hints.label(row)
            } else {
                String::new()
            };
            let prefix = if compact {
                format!("{marker}{hint:>2} ")
            } else {
                format!("{marker} {hint:>2} ")
            };
            let machine = self.machine(entry.pid);
            let down = machine.filter(|_| !entry.exited).and_then(machine_state);
            let mut spans = vec![
                Span::styled(prefix, BLUE),
                match down {
                    Some(icon) => Span::styled(format!("{} ", self.icons.get(icon)), MUTED),
                    None => Span::styled(
                        format!("{} ", self.icons.state(entry.state)),
                        color(entry.state),
                    ),
                },
            ];
            let entry_marks = marks(entry);
            let pad = marks_width.saturating_sub(Line::from(entry_marks.clone()).width());
            spans.extend(entry_marks);
            spans.push(Span::raw(" ".repeat(pad)));
            let (place, name, mut tail) = self.history_parts(entry, compact);
            if let Some(deletes) = self.deletes_in(entry) {
                tail.push_str(&format!(" · {deletes}"));
            }
            if !compact {
                spans.push(Span::styled(format!("{age:>3} "), MUTED));
                tail.push_str(&detail);
            }
            let room = rect
                .width
                .saturating_sub(Line::from(spans.clone()).width() as u16);
            // History lists every agent on its own, never beneath its manager.
            let conversation = self.conversation(entry);
            let member = self.teams.member_tag(&conversation);
            spans.extend(self.tagged(
                (&clean(&place), &clean(&name), &clean(&tail)),
                self.teams.managers.contains(&conversation),
                member.as_deref(),
                usize::from(room),
                if down.is_some() {
                    Style::default().fg(MUTED)
                } else {
                    Style::default()
                },
            ));
            frame.render_widget(Paragraph::new(Line::from(spans)).style(style), rect);
        }
        if self.history_rows.is_empty() {
            frame.render_widget(
                Paragraph::new(if compact {
                    "No activity"
                } else {
                    " No tracked activity matches. New agent activity appears here."
                })
                .style(Style::default().fg(MUTED))
                .wrap(Wrap { trim: true }),
                self.history_area,
            );
        }
    }

    fn is_expanded(&self, key: &str) -> bool {
        self.expanded_as(key, self.agent_windows.contains(key))
    }

    /// Whether a row is unfolded; `agent_window` is a tab of several
    /// panes with an agent the chooser started, open by default with tabs.
    fn expanded_as(&self, key: &str, agent_window: bool) -> bool {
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

    fn rebuild(&mut self) {
        let old = self.rows.get(self.selected).map(|r| r.key.clone());
        self.agent_windows.clear();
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
        for pane in &self.panes {
            project_keys
                .entry(pane.project())
                .or_insert_with(|| format!("archive-{}", pane.project()));
        }
        let group_key = |project: &str| {
            project_keys
                .get(project)
                .cloned()
                .unwrap_or_else(|| format!("archive-{project}"))
        };
        // Carry archive tree state into a restored native project session.
        let migrations: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Session)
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
        let query = self.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        let scope = self.search_scope.clone();
        // A row of `project` that `searchable` describes passes the search: in
        // the projects view, by its project's name, or only within one project.
        let passes = |project: &str, searchable: &str| match &scope {
            Some(SearchScope::Projects) => {
                let name = project.to_lowercase();
                words.iter().all(|word| name.contains(word))
            }
            Some(SearchScope::Agents(only)) if project != only => true,
            _ => words.iter().all(|word| searchable.contains(word)),
        };
        // Archives describe locations by name/index, never by live tmux IDs.
        // Check occupancy before applying filters: a hidden process still owns its tab.
        let mut archives: HashMap<String, Vec<(u32, usize)>> = HashMap::new();
        for (i, entry) in self.history.iter().enumerate() {
            let Some((session, index)) = archive_location(entry, &self.panes, &self.server) else {
                continue;
            };
            if self.hide_exited
                || !self
                    .agent_filter
                    .matches_provider(Provider::parse(&entry.provider))
                || (self.attention_only && !entry.activity().attention())
            {
                continue;
            }
            let searchable = format!(
                "{} {} {} {} {} {} {} {}",
                entry.project,
                entry.tab,
                entry.title,
                entry.provider,
                entry.cwd,
                entry.pane,
                entry.detail,
                entry.activity().label()
            )
            .to_lowercase();
            if !passes(&entry.project, &searchable) {
                continue;
            }
            archives.entry(session).or_default().push((index, i));
        }
        let mut sessions: HashMap<String, Vec<usize>> = HashMap::new();
        let mut hidden_match = false;
        for (i, p) in self.panes.iter().enumerate() {
            if p.managed_project.is_none()
                && archives
                    .get(&project_keys[p.project()])
                    .is_some_and(|entries| {
                        entries.iter().any(|(index, archive)| {
                            *index == p.window_index && !self.history[*archive].managed
                        })
                    })
            {
                continue;
            }
            let searchable = format!(
                "{} {} {} {} {} {} {}",
                p.project(),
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
            .to_lowercase();
            if !passes(p.project(), &searchable) {
                continue;
            }
            // A match the view or the needs-you filter hides, for the empty-list hint.
            if (self.agent_filter != View::All
                && !p
                    .agents
                    .iter()
                    .any(|a| self.agent_filter.matches_provider(a.provider)))
                || (self.attention_only
                    && !p
                        .agents
                        .iter()
                        .any(|a| matches!(a.state, State::Input | State::Approval)))
            {
                hidden_match = true;
                continue;
            }
            sessions
                .entry(project_keys[p.project()].clone())
                .or_default()
                .push(i);
        }
        for session in archives.keys() {
            sessions.entry(session.clone()).or_default();
        }
        if let Some(project) = &self.origin_project
            && (words.is_empty() || matches!(scope, Some(SearchScope::Agents(_))))
            && self.panes.iter().any(|pane| pane.project() == project)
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
                .filter(|i| self.panes[*i].project() == project)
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
            .to_lowercase();
            if !self
                .agent_filter
                .matches_provider(Provider::parse(&schedule.provider))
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
            let searchable = format!("{} {}", file.project, file.folder).to_lowercase();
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
        // Agents outside tmux join their git project, next to its tmux session.
        let hostless_projects: Vec<_> = self
            .unplaced
            .iter()
            .map(|found| self.unplaced_project(&found.agent))
            .collect();
        let mut hostless: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, found) in self.unplaced.iter().enumerate() {
            let agent = &found.agent;
            let searchable = format!(
                "{} {} {} {} {} {}",
                hostless_projects[index],
                agent.provider,
                agent.state.label(),
                agent.detail,
                agent.title,
                agent.cwd
            )
            .to_lowercase();
            if !self.agent_filter.matches_provider(agent.provider)
                || (self.attention_only && !matches!(agent.state, State::Input | State::Approval))
                || !passes(&hostless_projects[index], &searchable)
            {
                continue;
            }
            let session = group_key(&hostless_projects[index]);
            sessions.entry(session.clone()).or_default();
            hostless.entry(session).or_default().push(index);
        }
        let session_name = |session: &str, members: &[usize]| {
            members
                .first()
                .map(|i| self.panes[*i].project())
                .or_else(|| {
                    archives
                        .get(session)
                        .map(|entries| self.history[entries[0].1].project.as_str())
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
                    self.panes
                        .iter()
                        .map(Pane::project)
                        .find(|project| project_keys[project] == session)
                })
                .or_else(|| file_projects.get(session).map(String::as_str))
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
            let master_order =
                (name_b == self.config.master.project).cmp(&(name_a == self.config.master.project));
            if !master_order.is_eq() {
                return master_order;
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
                                    .map(|i| &self.unplaced[*i].agent),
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
        let (nested, moved, moved_hostless) = self.teams_shown(&sessions, &hostless);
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
                    self.panes
                        .iter()
                        .position(|p| {
                            project_keys[p.project()] == session && p.window_active && p.active
                        })
                        .or_else(|| {
                            self.panes
                                .iter()
                                .position(|p| project_keys[p.project()] == session)
                        })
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
                    .partition(|i| crate::scheduling_ui::finished(&self.schedules[**i], now));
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
            for &index in hostless.get(&session).into_iter().flatten() {
                if moved_hostless.contains(&index) {
                    continue;
                }
                let agent = &self.unplaced[index].agent;
                let key = format!("hostless:{}:{}", agent.provider, agent.pid);
                rows.push(Row {
                    key: key.clone(),
                    parent: Some(session.clone()),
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
                    ));
                }
            }
            let mut windows: std::collections::BTreeMap<(u32, String), Vec<usize>> =
                std::collections::BTreeMap::new();
            for i in members {
                windows
                    .entry((
                        self.panes[i].window_index,
                        format!("{:?}/{}", self.panes[i].server, self.panes[i].window),
                    ))
                    .or_default()
                    .push(i);
            }
            if let Some(entries) = archives.get(&session) {
                for (index, _) in entries {
                    windows.entry((*index, String::new())).or_default();
                }
            }
            for ((index, window_id), window) in windows {
                if let Some(entries) = archives.get(&session).filter(|_| window_id.is_empty()) {
                    for (_, archive) in entries.iter().filter(|(location, _)| *location == index) {
                        let entry = &self.history[*archive];
                        rows.push(Row {
                            key: format!("archive:{:?}", entry.agent_key()),
                            parent: Some(session.clone()),
                            kind: Kind::Window,
                            pane: None,
                            archive: Some(*archive),
                            members: vec![],
                            label: if entry.title.is_empty() {
                                entry.tab.clone()
                            } else {
                                format!("{index}: {}", entry.shown_title())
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
                let key = format!("{}\x1f{:?}/{}", session, p.server, p.window);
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
                    parent: Some(session.clone()),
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
                                self.panes[i].project(),
                                &project_keys,
                                &hostless_projects,
                                &nested,
                                0,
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
                            p.project(),
                            &project_keys,
                            &hostless_projects,
                            &nested,
                            0,
                        ));
                    }
                }
            }
            let label = rows[first - 1].label.clone();
            for file in self.teams.files.iter().filter(|file| file.project == label) {
                // The file's own row, first in its project, holding its
                // schedules and the declared agents not running at its top.
                let file_key = crate::project_file_ui::file_row_key(&file.folder);
                let searchable = format!(
                    "muxscope.toml {} {} {}",
                    file.project,
                    file.folder,
                    file.summary()
                )
                .to_lowercase();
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
                            label: "muxscope.toml".into(),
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
                    .to_lowercase();
                    let provider = agent.provider_kind();
                    if !provider.map_or(self.agent_filter == View::All, |provider| {
                        self.agent_filter.matches_provider(provider)
                    }) || (self.attention_only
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
            .and_then(|key| self.rows.iter().position(|r| r.key == key))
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

    /// Which members show beneath their manager, by its row, and so leave
    /// their own place. A manager's row is shown when its project is
    /// unfolded: its pane's row, or, folded, its tab's when every other
    /// agent there is its member; or its row outside tmux. Members show
    /// beneath it wherever they run, in the tree's order; the rest stay where
    /// they are.
    #[allow(clippy::type_complexity)]
    fn teams_shown(
        &self,
        sessions: &[(String, Vec<usize>)],
        hostless: &HashMap<String, Vec<usize>>,
    ) -> (
        HashMap<Anchor, (Vec<usize>, Vec<usize>)>,
        HashSet<usize>,
        HashSet<usize>,
    ) {
        let mut nested: HashMap<Anchor, (Vec<usize>, Vec<usize>)> = HashMap::new();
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
                    .key(&self.unplaced[index].agent)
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
            let mut anchor = |key: Option<&str>, manager: Option<&str>, at: Anchor| {
                if let (Some(key), Some(manager)) = (key, manager)
                    && self.teams.managers.contains(key)
                    && !anchors.contains_key(key)
                    && anchors.contains_key(manager)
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
                            self.teams.manager_of(agent),
                            Anchor::Pane(i),
                        );
                    }
                }
                for &index in hostless.get(session).into_iter().flatten() {
                    let agent = &self.unplaced[index].agent;
                    anchor(
                        self.teams.key(agent),
                        self.teams.manager_of(agent),
                        Anchor::Hostless(index),
                    );
                }
            }
            if !added {
                break;
            }
        }
        let mut seen = HashSet::new();
        for (session, members) in sessions {
            let mut members = members.clone();
            members.sort_by_key(|i| (self.panes[*i].window_index, self.panes[*i].index));
            for i in members {
                let pane = &self.panes[i];
                let Some(&anchor) = pane
                    .agents
                    .iter()
                    .find_map(|agent| anchors.get(self.teams.manager_of(agent)?))
                else {
                    continue;
                };
                if anchor == Anchor::Pane(i) {
                    continue;
                }
                // A linked tab shows its panes in each session; list them once.
                moved.insert(i);
                if seen.insert((pane.server.clone(), pane.id.clone())) {
                    nested.entry(anchor).or_default().0.push(i);
                }
            }
            for &index in hostless.get(session).into_iter().flatten() {
                if let Some(&anchor) = self
                    .teams
                    .manager_of(&self.unplaced[index].agent)
                    .and_then(|manager| anchors.get(manager))
                    .filter(|anchor| **anchor != Anchor::Hostless(index))
                {
                    moved_hostless.insert(index);
                    nested.entry(anchor).or_default().1.push(index);
                }
            }
        }
        (nested, moved, moved_hostless)
    }

    /// The rows of a manager's members beneath its row `parent`, each
    /// targeting its own pane, named with its project when not `project`, the
    /// one they are listed in; a member that manages has its own beneath it.
    #[allow(clippy::too_many_arguments)]
    fn member_rows(
        &self,
        (panes, hostless): &(Vec<usize>, Vec<usize>),
        parent: &str,
        project: &str,
        project_keys: &HashMap<&str, String>,
        hostless_projects: &[String],
        nested: &HashMap<Anchor, (Vec<usize>, Vec<usize>)>,
        depth: usize,
    ) -> Vec<Row> {
        // Deeper than any team the worker keeps loops; it stops here.
        const DEEPEST: usize = 32;
        let beneath = |anchor: Anchor, key: &str, rows: &mut Vec<Row>| {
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
        for &i in panes {
            let p = &self.panes[i];
            let mut title = titles(p.agents.iter());
            if title.is_empty() {
                title = p.agents.first().map_or_else(
                    || p.window_name.clone(),
                    |agent| crate::dialog::provider_name(agent.provider).to_owned(),
                );
            }
            // Its own pane row's key, so selection and tags follow it.
            let key = format!(
                "{}\x1f{:?}/{}.{}",
                project_keys[p.project()],
                p.server,
                p.window,
                p.id
            );
            rows.push(Row {
                key: key.clone(),
                parent: Some(parent.to_owned()),
                kind: Kind::Pane,
                pane: Some(i),
                archive: None,
                members: vec![i],
                agents: vec![],
                label: named(p.project(), title),
            });
            beneath(Anchor::Pane(i), &key, &mut rows);
        }
        for &index in hostless {
            let agent = &self.unplaced[index].agent;
            let key = format!("hostless:{}:{}", agent.provider, agent.pid);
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
            beneath(Anchor::Hostless(index), &key, &mut rows);
        }
        rows
    }

    /// While typing a search, the first row whose own name matches every
    /// word, so Enter opens what was searched for, not the project around it.
    fn select_search_match(&mut self) {
        let query = self.query.to_lowercase();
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
                                let label = row.label.to_lowercase();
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
            let label = row.label.to_lowercase();
            words.iter().all(|word| label.contains(word))
        }) {
            self.selected = index;
            self.keep_visible();
        }
    }

    fn keep_visible(&mut self) {
        let height = self.history_height.max(1);
        if self.history_selected < self.history_offset {
            self.history_offset = self.history_selected;
        }
        if self.history_selected >= self.history_offset + height {
            self.history_offset = self.history_selected.saturating_sub(height - 1);
        }
        self.history_offset = self
            .history_offset
            .min(self.history_rows.len().saturating_sub(height));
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

    fn move_by(&mut self, delta: isize) {
        let (_, _, _, selected) = self.active_position();
        self.select_position(selected.saturating_add_signed(delta));
    }

    fn jump_hints(&self) -> JumpHints {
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

    fn begin_jump(&mut self, input: String) {
        let hints = self.jump_hints();
        self.mode = Mode::Jump { input, hints };
    }

    fn activate_hint(&mut self, index: usize) -> bool {
        let Some(selected) = self.jump_hints().row(index) else {
            return false;
        };
        self.select_position(selected);
        self.mode = Mode::Normal;
        !self.config.confirm_jumps
    }

    fn branch(&mut self, open: bool) {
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
    fn set_expanded(&mut self, key: String, open: bool) {
        match key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX) {
            Some(folder) => {
                self.file_open.insert(folder.to_owned(), open);
                self.file_open_changed = true;
            }
            None => {
                self.expanded.insert(key, open);
            }
        }
    }

    fn all_branches(&mut self, open: bool) {
        self.config.expand = if open {
            Expand::Panes
        } else {
            Expand::Sessions
        };
        self.expanded.clear();
        self.rebuild();
    }

    fn move_project(&mut self, direction: isize) {
        if self.focus == Focus::History {
            let Some(current) = self.selected_history() else {
                return;
            };
            let project = |entry: &crate::history::Entry| {
                self.panes
                    .iter()
                    .find(|p| entry.matches_pane(p))
                    .map(|p| p.project().to_owned())
                    .unwrap_or_else(|| entry.project.clone())
            };
            let current = project(current);
            let len = self.history_rows.len();
            if let Some(index) = (1..len)
                .map(|step| {
                    (self.history_selected as isize + direction * step as isize)
                        .rem_euclid(len as isize) as usize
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
        let next = (position as isize + direction).rem_euclid(projects.len() as isize);
        self.selected = projects[next as usize];
        self.keep_visible();
    }

    /// Expand a pane's project (and its tab when it holds several panes), then
    /// select the most specific row for that exact pane.
    fn reveal(&mut self, index: usize) -> bool {
        let Some(pane) = self.panes.get(index) else {
            return false;
        };
        let project = project_key(pane.project(), &self.panes);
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

    /// Asks to stop the tagged rows' agents, or else the selection's.
    fn stop_mode(&mut self) {
        if self.stopping.is_some() {
            self.error = "Agents are still stopping.".into();
            return;
        }
        let mut targets: Vec<StopTarget> = Vec::new();
        let machines = self.teams.machines.clone();
        let mut add = |agent: &crate::codex::Agent, project: &str| {
            if targets.iter().any(|t| t.pid == agent.pid) {
                return;
            }
            let process_key = machines
                .get(&agent.pid)
                .map(|machine| machine.process_key.clone());
            let start = match &process_key {
                Some(_) => String::new(),
                None => crate::codex::process_start(agent.pid),
            };
            if start.is_empty() && process_key.is_none() {
                return;
            }
            targets.push(StopTarget {
                provider: agent.provider,
                pid: agent.pid,
                start,
                process_key,
                title: agent.title.clone(),
                project: project.to_owned(),
                state: agent.state,
            });
        };
        if self.focus == Focus::History && self.tags.is_empty() {
            if let Some(entry) = self.selected_history().filter(|entry| !entry.exited) {
                let found = self
                    .panes
                    .iter()
                    .flat_map(|pane| pane.agents.iter())
                    .chain(self.unplaced.iter().map(|found| &found.agent))
                    .find(|agent| agent.pid == entry.pid);
                if let Some(agent) = found {
                    add(agent, &entry.project);
                }
            }
        } else {
            for (index, row) in self.rows.iter().enumerate() {
                let chosen = if self.tags.is_empty() {
                    index == self.selected
                } else {
                    self.tags.contains(&row.key)
                };
                if !chosen || row.archive.is_some() {
                    continue;
                }
                for &member in &row.members {
                    let pane = &self.panes[member];
                    for agent in &pane.agents {
                        add(agent, pane.project());
                    }
                }
                for &index in &row.agents {
                    let agent = &self.unplaced[index].agent;
                    add(agent, &self.unplaced_project(agent));
                }
            }
        }
        if targets.is_empty() {
            self.error = "No running agent is selected.".into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Stop(targets);
    }

    fn is_master(&self, project: &str) -> bool {
        !self.config.master.project.is_empty() && project == self.config.master.project
    }

    /// A live agent as team actions name it, once the worker has listed it.
    fn team_agent(
        &self,
        agent: &crate::codex::Agent,
        project: &str,
        cwd: &str,
    ) -> Option<TeamAgent> {
        let key = self.teams.key(agent)?.to_owned();
        Some(TeamAgent {
            name: if agent.title.is_empty() {
                crate::dialog::provider_name(agent.provider).to_owned()
            } else {
                clean(&agent.title)
            },
            project: project.to_owned(),
            cwd: cwd.to_owned(),
            provider: Some(agent.provider),
            master: self.is_master(project),
            manager: self.teams.managers.contains(&key),
            managed_by: self.teams.managed_by.get(&key).cloned(),
            key,
        })
    }

    /// A recorded conversation as team actions name it.
    fn entry_agent(&self, entry: &crate::history::Entry) -> TeamAgent {
        let key = self.conversation(entry);
        let title = clean(&entry.shown_title());
        let provider = Provider::parse(&entry.provider);
        TeamAgent {
            name: if title.is_empty() {
                provider.map_or_else(
                    || entry.provider.clone(),
                    |provider| crate::dialog::provider_name(provider).to_owned(),
                )
            } else {
                title
            },
            project: entry.project.clone(),
            cwd: entry.cwd.clone(),
            provider,
            master: self.is_master(&entry.project),
            manager: self.teams.managers.contains(&key),
            managed_by: self.teams.managed_by.get(&key).cloned(),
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
            let agent = &self.unplaced[index].agent;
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

    /// The member tag a row shows: its manager's name, unless the row is
    /// drawn beneath its manager's.
    fn row_member_tag(&self, row: &Row) -> Option<String> {
        let key = self.row_conversation(row)?;
        let manager = self.teams.managed_by.get(&key)?;
        let beneath = row
            .parent
            .as_deref()
            .and_then(|parent| self.rows.iter().find(|other| other.key == parent))
            .is_some_and(|parent| {
                row_agents(parent, &self.panes, &self.unplaced)
                    .any(|agent| self.teams.key(agent) == Some(manager.as_str()))
            });
        if beneath {
            None
        } else {
            self.teams.member_tag(&key)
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
                    "{} {} in {}/muxscope.toml",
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
            "paused" | "failed" => format!(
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
            "Its project's muxscope.toml names it; rename it there: name in [agents.{id}] of {}/muxscope.toml.",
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

    /// The trust key: trusting the selected project's file, approving what it
    /// added (or the selected declared agent alone), or stopping trusting it,
    /// once confirmed.
    fn project_file_mode(&mut self) {
        // What the dialog would list did not read back: decide nothing on it.
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let decided = if let Some((file, agent)) = self.placeholder(row) {
            let only = (agent.state == "awaiting_approval").then_some(("agent", agent.id.as_str()));
            if only.is_none() && file.state == "trusted" {
                Err(format!(
                    "{} is not waiting for approval; {} on its project decides about the file.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ))
            } else {
                crate::project_file_ui::decide(file, only, &self.icons)
            }
        } else {
            let file = self
                .current_project()
                .and_then(|project| self.row_file(&self.rows[project]));
            match file {
                Some(file) => crate::project_file_ui::decide(file, None, &self.icons),
                None => Err("This project has no muxscope.toml.".into()),
            }
        };
        match decided {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    /// Starts the selected declared agent when it is paused or failed.
    fn start_declared(&mut self, socket: &std::path::Path) -> bool {
        let Some((file, agent)) = self
            .rows
            .get(self.selected)
            .and_then(|row| self.placeholder(row))
        else {
            return false;
        };
        if !crate::project_file_ui::startable(agent.state) {
            self.error = match agent.state {
                "awaiting_approval" => format!(
                    "{} waits for your approval: {} approves it.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ),
                "untrusted" => format!(
                    "Its project's muxscope.toml waits for your trust: {} trusts it.",
                    self.config.keys.label(Action::Trust)
                ),
                _ => format!(
                    "{} is starting; the worker keeps it running.",
                    agent.shown_name()
                ),
            };
            return true;
        }
        let (folder, id) = (file.folder.clone(), agent.id.clone());
        match crate::server::shared(socket)
            .map_err(|error| format!("{error:#}"))
            .and_then(|server| crate::project_file_ui::start(&server, &folder, &id))
        {
            Ok(notice) => self.notice = notice,
            Err(error) => self.error = error,
        }
        true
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
                self.unplaced_project(&self.unplaced[index].agent)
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

    /// Asks to make the selected agent the manager of the tagged agents.
    fn absorb_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let keys = &self.config.keys;
        let members = self.tagged_team_agents();
        if members.is_empty() {
            self.error = format!(
                "Tag the agents to manage with {}, then select their manager and press {}.",
                keys.label(Action::Tag),
                keys.label(Action::Absorb)
            );
            return;
        }
        let manager = match self.selected_team_agents().as_slice() {
            [manager] => manager.clone(),
            [] => {
                self.error = "Select the agent that should manage the tagged ones.".into();
                return;
            }
            _ => {
                self.error = "The selection shows several agents; select the one that should manage the tagged ones.".into();
                return;
            }
        };
        let refusal = if manager.master {
            Some("The Master leads every agent already; it does not manage a team.".into())
        } else if let Some(above) = members
            .iter()
            .find(|member| self.teams.under(&manager.key, &member.key))
        {
            Some(format!(
                "{} leads {}'s team, so it cannot join it; untag it.",
                above.name, manager.name
            ))
        } else if members.iter().any(|member| member.key == manager.key) {
            Some(format!(
                "{} is tagged; untag it, or select another agent to manage the tagged ones.",
                manager.name
            ))
        } else {
            self.team_refusal(&members)
        };
        if let Some(refusal) = refusal {
            self.error = refusal;
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Absorb { manager, members };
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

    /// Opens the selected manager's "Team model & effort".
    fn team_choice_dialog(&mut self, hosts: &Hosts) {
        match self.team_choice_manager() {
            Ok(manager) => {
                self.team_dialog =
                    Some(crate::launch_ui::TeamDialog::new(manager.key, manager.name).load(hosts));
            }
            Err(error) => self.error = error,
        }
    }

    /// Asks to release the tagged agents, or else the selection's, from
    /// their teams; a manager among them stops managing.
    /// Whether a row's agent, or any of a tab's, is muted.
    fn row_muted(&self, row: &Row) -> bool {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return self.teams.muted.contains(&self.conversation(entry));
        }
        row.kind != Kind::Session
            && row_agents(row, &self.panes, &self.unplaced).any(|agent| {
                self.teams
                    .key(agent)
                    .is_some_and(|key| self.teams.muted.contains(key))
            })
    }

    /// Whether a row's conversation, or any of a tab's, is kept.
    fn row_kept(&self, row: &Row) -> bool {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return self.entry_kept(entry);
        }
        row.kind != Kind::Session
            && row_agents(row, &self.panes, &self.unplaced).any(|agent| {
                self.teams
                    .key(agent)
                    .is_some_and(|key| self.teams.kept.contains(key))
            })
    }

    fn entry_kept(&self, entry: &crate::history::Entry) -> bool {
        self.teams.kept.contains(&self.conversation(entry))
    }

    /// When auto-delete deletes an exited conversation, as "deletes in 2d".
    fn deletes_in(&self, entry: &crate::history::Entry) -> Option<String> {
        if !entry.exited {
            return None;
        }
        let at = *self.teams.deletes.get(&self.conversation(entry))?;
        Some(deletes_in(at, chrono::Utc::now().timestamp_millis()))
    }

    /// The conversations the keep key changes, the tagged agents' or else
    /// the selection's, and whether it keeps them: not when every one is
    /// kept already. `tagged` false takes the selection alone.
    fn keep_targets(&self, tagged: bool) -> Result<(Vec<String>, bool), String> {
        let tagged = tagged && !self.tags.is_empty();
        let agents = if tagged {
            self.tagged_team_agents()
        } else {
            self.selected_team_agents()
        };
        if agents.is_empty() {
            return Err(if tagged {
                "No tagged row has a conversation the worker lists."
            } else {
                "Select an agent or a conversation to keep."
            }
            .into());
        }
        let kept = !agents
            .iter()
            .all(|agent| self.teams.kept.contains(&agent.key));
        Ok((agents.into_iter().map(|agent| agent.key).collect(), kept))
    }

    fn toggle_keep(&mut self, socket: &std::path::Path, tagged: bool) {
        if self.keeping.is_some() {
            self.error = "A keep is still under way.".into();
            return;
        }
        match self.keep_targets(tagged) {
            Ok((keys, kept)) => {
                self.notice = if kept { "Keeping…" } else { "Unkeeping…" }.into();
                self.keeping = Some(keep_agents(socket, keys, kept));
            }
            Err(error) => self.error = error,
        }
    }

    /// The conversations the mute key changes, the tagged agents' or else
    /// the selection's, and whether it mutes them: not when every one is
    /// muted already. `tagged` false takes the selection alone.
    fn mute_targets(&self, tagged: bool) -> Result<(Vec<String>, bool), String> {
        let tagged = tagged && !self.tags.is_empty();
        let agents = if tagged {
            self.tagged_team_agents()
        } else {
            self.selected_team_agents()
        };
        if agents.is_empty() {
            return Err(if tagged {
                "No tagged row has an agent the worker lists."
            } else {
                "Select an agent to mute."
            }
            .into());
        }
        let muted = !agents
            .iter()
            .all(|agent| self.teams.muted.contains(&agent.key));
        Ok((agents.into_iter().map(|agent| agent.key).collect(), muted))
    }

    fn toggle_mute(&mut self, socket: &std::path::Path, tagged: bool) {
        if self.muting.is_some() {
            self.error = "A mute is still under way.".into();
            return;
        }
        match self.mute_targets(tagged) {
            Ok((keys, muted)) => {
                self.notice = if muted { "Muting…" } else { "Unmuting…" }.into();
                self.muting = Some(mute_agents(socket, keys, muted));
            }
            Err(error) => self.error = error,
        }
    }

    fn release_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let chosen = if self.tags.is_empty() {
            self.selected_team_agents()
        } else {
            self.tagged_team_agents()
        };
        let agents: Vec<_> = chosen
            .into_iter()
            .filter(|agent| agent.manager || agent.managed_by.is_some())
            .collect();
        if agents.is_empty() {
            self.error = if self.tags.is_empty() {
                "The selection is in no team."
            } else {
                "No tagged agent is in a team."
            }
            .into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Release(agents);
    }

    /// The confirmation of a team change: who joins or leaves which team.
    fn draw_team(&mut self, frame: &mut Frame) {
        let muted = Style::default().fg(MUTED);
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let (title, agents, note, color, confirm) = match &self.mode {
            Mode::Absorb { manager, members } => (
                format!(
                    "Make {} the manager of {} tagged agent{}?",
                    crate::dialog::head(&manager.name, 32),
                    members.len(),
                    plural(members.len())
                ),
                members.clone(),
                format!(
                    "{} Agents in another team move to this one; every agent keeps running.",
                    if manager.manager {
                        format!("{} gets a prompt naming who joined.", manager.name)
                    } else {
                        format!(
                            "{} becomes a manager and gets its brief: the manager instructions and its team.",
                            manager.name
                        )
                    }
                ),
                BLUE,
                "make manager",
            ),
            Mode::Release(agents) => {
                // A manager in a team leaves it and keeps its own.
                let dissolving = agents
                    .iter()
                    .filter(|agent| agent.manager && agent.managed_by.is_none())
                    .count();
                let leaving = agents.len() - dissolving;
                (
                    match (leaving, dissolving) {
                        (n, 0) => format!(
                            "Release {n} agent{} from {} manager?",
                            plural(n),
                            if n == 1 { "its" } else { "their" }
                        ),
                        (0, n) => format!("Dissolve {n} team{}?", plural(n)),
                        (a, b) => format!(
                            "Release {a} agent{} and dissolve {b} team{}?",
                            plural(a),
                            plural(b)
                        ),
                    },
                    agents.clone(),
                    "Every agent keeps running. A manager that keeps its team gets a prompt naming who left; a dissolved team's members go on without a manager.".to_owned(),
                    crate::dialog::PEACH,
                    "release",
                )
            }
            _ => return,
        };
        let manager = match &self.mode {
            Mode::Absorb { manager, .. } => Some(manager.key.clone()),
            _ => None,
        };
        let mut lines = Vec::new();
        for agent in &agents {
            let (glyph, provider_color) = self.icons.provider(agent.provider);
            let mut spans = vec![Span::styled(
                format!("{glyph} "),
                Style::default().fg(provider_color),
            )];
            spans.extend(team_lead(&self.teams, &agent.key));
            spans.push(Span::styled(
                agent.name.clone(),
                Style::default().fg(FG).bold(),
            ));
            spans.extend(team_trail(&self.teams, &agent.key));
            lines.push(Line::from(spans));
            let place = match (&manager, &agent.managed_by) {
                (_, None) if agent.manager => {
                    let count = self.teams.members(&agent.key);
                    format!(
                        "stops managing; its {count} member{} go on without it",
                        plural(count)
                    )
                }
                (Some(manager), Some(other)) if manager == other => "already its member".into(),
                (None, Some(other)) if agent.manager => {
                    format!("leaves {}'s team and keeps its own", self.teams.name(other))
                }
                (_, Some(other)) => format!("leaves {}'s team", self.teams.name(other)),
                (_, None) => String::new(),
            };
            lines.push(Line::styled(
                if place.is_empty() {
                    format!("  {}", agent.project)
                } else {
                    format!("  {} · {place}", agent.project)
                },
                muted,
            ));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(note, muted));
        let area = frame.area();
        let width = self.overlay_width(area, 84);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let inner = crate::dialog::modal_colored(
            frame,
            &title,
            width,
            count.saturating_add(5).min(area.height),
            color,
        );
        let areas = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.help_max_scroll = count.saturating_sub(areas[1].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[1]);
        let keys = &self.config.keys;
        let mut hints = vec![
            (keys.label(Action::Confirm), confirm),
            (keys.label(Action::Cancel), "cancel"),
        ];
        if self.help_max_scroll > 0 {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::PageUp),
                    keys.label(Action::PageDown)
                ),
                "scroll",
            ));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[2]);
    }

    /// The confirmation of a decision about a project file: what it starts
    /// and schedules, or what stopping trusting it does.
    fn draw_project_file(&mut self, frame: &mut Frame) {
        let Mode::ProjectFile(confirm) = &self.mode else {
            return;
        };
        let (title, confirm_label, color) = match confirm.decision {
            crate::project_file_ui::Decision::Trust => (confirm.title.clone(), "trust", BLUE),
            crate::project_file_ui::Decision::Approve(_) => {
                (confirm.title.clone(), "approve", BLUE)
            }
            crate::project_file_ui::Decision::Untrust => {
                (confirm.title.clone(), "stop trusting", crate::dialog::PEACH)
            }
        };
        let mut lines = confirm.lines.clone();
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            confirm.note.clone(),
            Style::default().fg(MUTED),
        ));
        let area = frame.area();
        let width = self.overlay_width(area, 96);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let inner = crate::dialog::modal_colored(
            frame,
            &title,
            width,
            count.saturating_add(5).min(area.height),
            color,
        );
        let areas = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.help_max_scroll = count.saturating_sub(areas[1].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[1]);
        let keys = &self.config.keys;
        let mut hints = vec![
            (keys.label(Action::Confirm), confirm_label),
            (keys.label(Action::Cancel), "cancel"),
        ];
        if self.help_max_scroll > 0 {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::PageUp),
                    keys.label(Action::PageDown)
                ),
                "scroll",
            ));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[2]);
    }

    /// A project file's info: what it declares and where it stands, with
    /// what the trust key decides about it.
    fn draw_file_info(&mut self, frame: &mut Frame) {
        let Mode::FileInfo(folder) = &self.mode else {
            return;
        };
        let keys = &self.config.keys;
        let trust = keys.label(Action::Trust);
        let file = self.teams.files.iter().find(|file| &file.folder == folder);
        let actions = file.and_then(file_actions);
        let (title, lines) = match file {
            Some(file) => (
                format!("{}'s muxscope.toml", file.project),
                crate::project_file_ui::info(file, &self.icons, &trust, actions),
            ),
            None => (
                "muxscope.toml".to_owned(),
                vec![Line::raw(format!(
                    "The worker no longer lists {}/muxscope.toml.",
                    folder.trim_end_matches('/')
                ))],
            ),
        };
        let area = frame.area();
        let width = self.overlay_width(area, 100);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let inner = crate::dialog::modal(
            frame,
            &title,
            width,
            count.saturating_add(4).min(area.height),
        );
        let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
        self.help_max_scroll = count.saturating_sub(areas[0].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[0]);
        let mut hints = Vec::new();
        if let Some(actions) = actions {
            hints.push((trust, actions));
        }
        hints.push((keys.label(Action::Cancel), "close"));
        if self.help_max_scroll > 0 {
            hints.push((
                format!("{}/{}", keys.label(Action::Up), keys.label(Action::Down)),
                "scroll",
            ));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[1]);
    }

    /// The trust key on a project file's info: the same decision as on its
    /// row, confirmed the same way.
    fn decide_file(&mut self, folder: &str) {
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(file) = self.teams.files.iter().find(|file| file.folder == folder) else {
            self.error = "The worker no longer lists that project file.".into();
            self.mode = Mode::Normal;
            return;
        };
        match crate::project_file_ui::decide(file, None, &self.icons) {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    fn draw_stop(&mut self, frame: &mut Frame, targets: &[StopTarget]) {
        let muted = Style::default().fg(MUTED);
        let mut lines = Vec::new();
        for target in targets {
            let (glyph, color) = self.icons.provider(target.provider);
            let key = self
                .teams
                .live
                .get(&(target.provider, target.pid))
                .cloned()
                .unwrap_or_default();
            let mut spans = vec![Span::styled(
                format!("{glyph} "),
                Style::default().fg(color),
            )];
            spans.extend(team_lead(&self.teams, &key));
            spans.push(Span::styled(
                if target.title.is_empty() {
                    target.provider.to_string()
                } else {
                    clean(&target.title)
                },
                Style::default().fg(FG).bold(),
            ));
            spans.extend(team_trail(&self.teams, &key));
            lines.push(Line::from(spans));
            lines.push(Line::styled(
                format!(
                    "  {} · {} · {}",
                    target.project,
                    target.state.label().to_lowercase(),
                    process_label(target.pid, target.process_key.as_deref())
                ),
                muted,
            ));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Each agent process exits; its conversation and Telegram topic stay and can be restored from history. Agents with an open question or approval are left running.",
            muted,
        ));
        let area = frame.area();
        let width = self.overlay_width(area, 84);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let title = if targets.len() == 1 {
            "Stop this agent?".to_owned()
        } else {
            format!("Stop {} agents?", targets.len())
        };
        let inner = crate::dialog::modal_colored(
            frame,
            &title,
            width,
            count.saturating_add(5).min(area.height),
            crate::dialog::PEACH,
        );
        let areas = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.help_max_scroll = count.saturating_sub(areas[1].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[1]);
        let keys = &self.config.keys;
        let mut hints = vec![
            (keys.label(Action::Confirm), "stop"),
            (keys.label(Action::Cancel), "cancel"),
        ];
        if self.help_max_scroll > 0 {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::PageUp),
                    keys.label(Action::PageDown)
                ),
                "scroll",
            ));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[2]);
    }

    fn kill_mode(&mut self, tagged: bool) {
        if !tagged
            && let Some((file, agent)) = self
                .rows
                .get(self.selected)
                .and_then(|row| self.placeholder(row))
        {
            self.error = format!(
                "{} is not running; take it out of {}/muxscope.toml, or stop trusting the file, to stop it running.",
                agent.shown_name(),
                file.folder.trim_end_matches('/')
            );
            return;
        }
        let chosen: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                if tagged {
                    self.tags.contains(&r.key)
                } else {
                    *i == self.selected
                }
            })
            .map(|(_, r)| r)
            .collect();
        let scopes: Vec<_> = chosen
            .iter()
            .filter(|row| row.archive.is_none())
            .filter_map(|row| {
                Some(match row.kind {
                    Kind::Session => SelectionScope::Project(row.label.clone()),
                    Kind::Window => {
                        let pane = self.panes.get(row.pane?)?;
                        SelectionScope::Window {
                            project: pane.project().to_owned(),
                            server: pane.server.clone(),
                            session: pane.session.clone(),
                            window: pane.window.clone(),
                        }
                    }
                    Kind::Pane => {
                        let pane = self.panes.get(row.pane?)?;
                        SelectionScope::Pane {
                            server: pane.server.clone(),
                            session: pane.session.clone(),
                            pane: pane.id.clone(),
                        }
                    }
                })
            })
            .collect();
        // Confirmation retains logical scopes, while mutations remain exact.
        let targets = self
            .panes
            .iter()
            .filter(|pane| scopes.iter().any(|scope| scope.contains(pane)))
            .map(|pane| (Kind::Pane, pane.location()))
            .collect::<Vec<_>>();
        let mut entries = crate::history::live_entries(&self.panes, &[])
            .into_iter()
            .filter(|entry| {
                self.panes
                    .iter()
                    .any(|pane| Deletion::contains(&targets, pane) && entry.matches_pane(pane))
            })
            .collect::<Vec<_>>();
        for entry in &mut entries {
            if let Some(saved) = self.history.iter().find(|saved| {
                saved.agent_key() == entry.agent_key() && saved.session_id == entry.session_id
            }) {
                entry.title.clone_from(&saved.title);
                entry.session_file.clone_from(&saved.session_file);
            }
        }
        for row in &chosen {
            if let Some(entry) = row.archive.and_then(|index| self.history.get(index))
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        for entry in &self.history {
            let Some((session, index)) = archive_location(entry, &self.panes, &self.server) else {
                continue;
            };
            let selected = chosen.iter().any(|row| match row.kind {
                Kind::Session => row.key == session,
                Kind::Window => row.pane.is_some_and(|pane| {
                    !entry.managed
                        && self.panes[pane].managed_project.is_none()
                        && project_key(self.panes[pane].project(), &self.panes) == session
                        && self.panes[pane].window_index == index
                }),
                Kind::Pane => false,
            });
            if selected
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        // The worker never closes the chooser's own terminal; say so before
        // asking, not after.
        if self
            .panes
            .iter()
            .any(|pane| Deletion::contains(&targets, pane) && chooser_ancestor(pane.pid))
        {
            self.error =
                "That includes the chooser's own terminal; close it from another one.".into();
            return;
        }
        if !targets.is_empty() || !entries.is_empty() {
            match Deletion::new(&self.server, targets, &self.panes, entries) {
                Ok(mut deletion) => {
                    deletion.scoped_members = Deletion::scope_members(&scopes, &self.panes);
                    deletion.scopes = scopes;
                    if let Err(error) = deletion.validate_members(&self.panes) {
                        self.error = error.to_string();
                        return;
                    }
                    self.help_scroll = 0;
                    self.mode = Mode::Kill {
                        deletion,
                        machine_plan: None,
                    };
                }
                Err(error) => self.error = error.to_string(),
            }
        } else if chosen.iter().any(|row| {
            row.hostless()
                .is_some_and(|index| self.machine(self.unplaced[index].agent.pid).is_some())
        }) {
            self.error = format!(
                "A machine's agents have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        } else if chosen.iter().any(|row| row.hostless().is_some()) {
            self.error = format!(
                "Agents outside tmux have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        frame.render_widget(Block::default().style(Style::default().bg(BG).fg(FG)), area);
        if let Some(screen) = &self.tasks_screen {
            screen.draw(frame, &self.config.keys, &self.hub);
            return;
        }
        if let Some(manager) = &self.schedule_manager {
            manager.draw(
                frame,
                &self.config.keys,
                self.scheduler_running,
                &self.schedules,
                &self.schedule_runs,
            );
            return;
        }
        // Beneath the schedules and tasks it opens, which return to it.
        if let Some(screen) = &self.overview {
            let status = if !self.error.is_empty() {
                Some((crate::machines_ui::refusal(&self.error), true))
            } else if !self.notice.is_empty() {
                Some((self.notice.as_str(), false))
            } else {
                None
            };
            screen.draw(
                frame,
                &self.config.keys,
                &self.icons,
                self.interaction.is_some(),
                status,
                self.config.compact.active(area.width, area.height),
            );
            // Typing needs the terminal on screen, as in the tree's preview.
            self.preview_area = screen.terminal_area();
            // Its agents' close and stop confirm over it, and a rename asks
            // for the name there.
            match &self.mode {
                Mode::Kill {
                    deletion,
                    machine_plan: _,
                } => {
                    let deletion = deletion.clone();
                    self.draw_deletion(frame, &deletion);
                }
                Mode::Stop(targets) => {
                    let targets = targets.clone();
                    self.draw_stop(frame, &targets);
                }
                Mode::Name { .. } => self.draw_name(frame),
                _ => {}
            }
            return;
        }
        let compact = self.config.compact.active(area.width, area.height);
        let (min_width, min_height) = if compact { (20, 6) } else { (35, 8) };
        if area.width < min_width || area.height < min_height {
            self.tree_area = Rect::default();
            self.projects_area = Rect::default();
            self.history_area = Rect::default();
            self.preview_area = Rect::default();
            frame.render_widget(
                Paragraph::new(format!(
                    "Muxscope · enlarge terminal to at least {min_width} × {min_height}"
                ))
                .wrap(Wrap { trim: true }),
                area,
            );
            // Open dialogs stay usable on terminals too small for the tree.
            if let Some(dialog) = &self.session_dialog {
                dialog.draw(frame, &self.config.keys);
            } else if let Some(dialog) = &self.launch_dialog {
                dialog.draw(frame, &self.config.keys);
            } else if let Some(dialog) = &self.team_dialog {
                dialog.draw(frame, &self.config.keys);
            }
            return;
        }
        let layout = Layout::vertical([
            Constraint::Length(if compact { 0 } else { 2 }),
            Constraint::Length(if compact {
                u16::from(matches!(self.mode, Mode::Search) || !self.query.is_empty())
            } else {
                1
            }),
            Constraint::Min(1),
            Constraint::Length(if compact {
                u16::from(
                    !self.error.is_empty()
                        || self.worker_error.is_some()
                        || self.config.layout.error.is_some(),
                )
            } else {
                2
            }),
        ])
        .split(area);
        let mut unique = HashSet::new();
        // Agents outside tmux count too, as the overview counts them.
        let agents: Vec<_> = self
            .panes
            .iter()
            .flat_map(|p| &p.agents)
            .chain(self.unplaced.iter().map(|found| &found.agent))
            .filter(|a| unique.insert(a.pid))
            .collect();
        let total_sessions = self
            .panes
            .iter()
            .map(|p| p.project())
            .collect::<HashSet<_>>()
            .len();
        let waiting = agents
            .iter()
            .filter(|a| matches!(a.state, State::Input | State::Approval))
            .count();
        let running = agents.iter().filter(|a| a.state == State::Running).count();
        let mut header = vec![
            Span::styled(" MUXSCOPE ", Style::default().fg(BLUE).bold()),
            Span::raw(format!(
                " {total_sessions} sessions   {} panes   ",
                self.panes.len()
            )),
            Span::styled(
                format!("{} {running}  ", self.icons.get(Icon::Running)),
                GREEN,
            ),
            Span::styled(
                format!("{} {waiting}  ", self.icons.get(Icon::Input)),
                YELLOW,
            ),
        ];
        for provider in Provider::ALL {
            let count = agents
                .iter()
                .filter(|agent| agent.provider == provider)
                .count();
            // Keep the original counters; additional providers occupy space only
            // while present so ordinary two-provider layouts remain compact.
            if count == 0 && !matches!(provider, Provider::Codex | Provider::Omp) {
                continue;
            }
            header.push(provider_span(provider, &self.icons, &self.large_icons));
            header.push(Span::styled(format!("{count}  "), MUTED));
        }
        frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);
        let problem = self.worker_error.clone().or_else(|| {
            self.config
                .layout
                .error
                .as_ref()
                .map(|error| format!("{error}; using the default layout"))
        });
        if let Some(error) = problem.as_deref()
            && layout[0].height > 1
        {
            frame.render_widget(
                Paragraph::new(format!(" {}", clean(error))).style(Style::default().fg(RED)),
                Rect::new(layout[0].x, layout[0].y + 1, layout[0].width, 1),
            );
        }
        let mode = if self.attention_only {
            "NEEDS YOU"
        } else {
            self.agent_filter
                .provider()
                .map(|provider| self.icons.provider(provider).0)
                .unwrap_or_else(|| self.agent_filter.label())
        };
        let sort = match self.config.sort {
            Sort::Name => "name",
            Sort::Activity => "activity",
            Sort::Status => "status",
        };
        let search = if matches!(self.mode, Mode::Search) {
            format!(" /{}█", self.query)
        } else if self.query.is_empty() {
            format!(" {} search", self.config.keys.label(Action::Search))
        } else {
            format!(" /{}", self.query)
        };
        let search_line = if compact {
            search
        } else {
            format!(
                " {mode}  ·  {sort}{}{}  ·{search}",
                if self.reverse { " ↓" } else { "" },
                if self.hide_exited {
                    "  ·  exited hidden"
                } else {
                    ""
                }
            )
        };
        let search_scroll = if compact && matches!(self.mode, Mode::Search) {
            Span::raw(&search_line)
                .width()
                .saturating_sub(layout[1].width as usize) as u16
        } else {
            0
        };
        frame.render_widget(
            Paragraph::new(search_line)
                .scroll((0, search_scroll))
                .style(Style::default().fg(MUTED)),
            layout[1],
        );
        let body = layout[2];
        let preview_visible = self.preview_visible(area.width, area.height);
        let history_shown = self.history_shown();
        let list = self.list_panel();
        let focus = if self.interaction.is_some() {
            Panel::Preview
        } else if self.focus == Focus::History && history_shown {
            Panel::History
        } else {
            list
        };
        let placed = if compact && self.interaction.is_some() {
            // Typing takes the whole screen.
            vec![(Panel::Preview, body)]
        } else if compact {
            // One list with history in its lower half. The projects view's
            // list is the projects, or the selected project's agents.
            if history_shown && body.height >= 6 {
                let history = (body.height / 2).clamp(3, body.height - 3);
                let halves = Layout::vertical([
                    Constraint::Length(body.height - history),
                    Constraint::Length(history),
                ])
                .split(body);
                vec![(list, halves[0]), (Panel::History, halves[1])]
            } else if focus == Panel::History {
                vec![(Panel::History, body)]
            } else {
                vec![(list, body)]
            }
        } else {
            self.config.layout.place(
                body,
                |panel| match panel {
                    Panel::History => history_shown,
                    Panel::Preview => preview_visible,
                    _ => true,
                },
                focus,
            )
        };
        self.tree_area = Rect::default();
        self.projects_area = Rect::default();
        self.history_area = Rect::default();
        self.preview_area = Rect::default();
        // The lists first: history and the preview follow their selection.
        for (panel, rect) in &placed {
            if matches!(panel, Panel::Tree | Panel::Projects | Panel::Agents) {
                self.draw_list(frame, *rect, *panel, compact);
            }
        }
        for (panel, rect) in placed {
            match panel {
                Panel::History => self.draw_history(frame, rect, compact),
                Panel::Preview => self.draw_preview(frame, rect, compact),
                _ => {}
            }
        }
        let hint_action = if self.config.confirm_jumps {
            "select"
        } else {
            "open"
        };
        let hint_result = if self.config.confirm_jumps {
            "Selects the row; confirm opens"
        } else {
            "Opens the row immediately"
        };
        let first_hint = self.config.keys.hint(0, self.jump_hints().count.max(2));
        let next_hint = self.config.keys.hint(1, self.jump_hints().count.max(2));
        let hint_origin = if self.config.relative_jumps {
            format!("{first_hint} is the selection; {next_hint} is the next visible row")
        } else {
            format!("{first_hint} is the first visible row")
        };
        // Compact mode has no header, where the worker's problem shows.
        let worker_error = problem.as_deref().filter(|_| compact);
        let footer = if !self.error.is_empty() {
            // A machine's refusal shows its sentence, not its reason code.
            crate::machines_ui::refusal(&self.error).to_owned()
        } else if let Some(error) = worker_error {
            clean(error)
        } else if !self.warning.is_empty() {
            self.warning.clone()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if self.interaction.is_some() {
            format!(
                "Typing in terminal · {} returns to navigation",
                self.preview_return_keys()
            )
        } else if matches!(self.mode, Mode::Search) {
            // Letters type into the search, so only other keys act.
            let keys = &self.config.keys;
            crate::dialog::hint_text([
                (keys.typing_label(Action::Confirm), "keep filter"),
                (keys.typing_label(Action::Cancel), "clear"),
                (keys.typing_label(Action::Down), "move"),
                (keys.typing_label(Action::NextProject), "project"),
                (keys.typing_label(Action::ClearInput), "clear text"),
            ])
        } else if !self.tags.is_empty() {
            let keys = &self.config.keys;
            // Tagged agents can get a manager: a new one, or the selected agent.
            let agents = !self.tagged_team_agents().is_empty();
            let team = |action: Action| {
                if agents {
                    keys.label(action)
                } else {
                    String::new()
                }
            };
            crate::dialog::hint_text([
                (self.tags.len().to_string(), "tagged"),
                (keys.label(Action::Tag), "tag/untag"),
                (team(Action::NewAgent), "new manager"),
                (team(Action::Absorb), "selected manages them"),
                (team(Action::Release), "release"),
                (keys.label(Action::CloseTagged), "close tagged"),
                (keys.label(Action::Stop), "stop tagged"),
                (team(Action::Mute), "mute/unmute tagged"),
                (team(Action::Keep), "keep/unkeep tagged"),
                (keys.label(Action::ClearTags), "clear tags"),
                (keys.label(Action::Help), "help"),
            ])
        } else if self.selected_entry().is_some_and(|entry| entry.exited) {
            let keys = &self.config.keys;
            crate::dialog::hint_text([
                (keys.label(Action::NewSession), "new session"),
                (keys.label(Action::Confirm), "restore"),
                (keys.label(Action::Close), "delete history"),
                (keys.label(Action::Keep), self.keep_hint()),
                (keys.label(Action::Schedule), "schedule"),
                (keys.label(Action::FocusHistory), self.focus_hint()),
                (keys.label(Action::Help), "help"),
            ])
        } else {
            let hints = [
                (Action::NewSession, "new session"),
                (Action::NewAgent, "new agent"),
                (Action::Schedule, "schedule"),
                (Action::Tasks, "tasks"),
                (Action::Calendar, "calendar"),
                (Action::Overview, "overview"),
                (Action::FocusHistory, self.focus_hint()),
                (Action::Down, "move"),
                // In the projects view, the way to the other list.
                (
                    Action::Confirm,
                    if self.opens_agents() {
                        "agents"
                    } else if self
                        .rows
                        .get(self.selected)
                        .and_then(|row| self.placeholder(row))
                        .is_some_and(|(_, agent)| crate::project_file_ui::startable(agent.state))
                    {
                        "start"
                    } else if self
                        .rows
                        .get(self.selected)
                        .and_then(|row| self.file_of_row(row))
                        .is_some()
                    {
                        "info"
                    } else {
                        "open"
                    },
                ),
                (Action::Trust, self.trust_hint().unwrap_or_default()),
                (Action::Collapse, "projects"),
                (Action::NextProject, "project"),
                (Action::PreviewEnter, "type"),
                (Action::Jump, "jump"),
                (Action::Search, "search"),
                (Action::Attention, "waiting"),
                (Action::Tag, "select"),
                (Action::Release, "release from team"),
                (Action::TeamChoice, "team model & effort"),
                (Action::Mute, self.mute_hint()),
                (Action::Keep, self.keep_hint()),
                (Action::Stop, "stop"),
                (Action::Help, "help"),
                (Action::Quit, "close"),
            ]
            .into_iter()
            .filter(|(action, _)| {
                (!matches!(action, Action::Tasks | Action::Calendar)
                    || !matches!(self.hub, crate::tasks_ui::Hub::Off))
                    && (*action != Action::Collapse
                        || (self.focus == Focus::Tree && self.list_panel() == Panel::Agents))
                    && (!matches!(action, Action::Mute | Action::Keep)
                        || !self.selected_team_agents().is_empty())
                    // Release only while the selection is in a team.
                    && (*action != Action::Release
                        || self
                            .selected_team_agents()
                            .iter()
                            .any(|agent| agent.manager || agent.managed_by.is_some()))
                    && (*action != Action::Trust || self.trust_hint().is_some())
                    // The team's model and effort only on a manager.
                    && (*action != Action::TeamChoice
                        || self.selected_team_agents().iter().any(|agent| agent.manager))
            })
            .map(|(action, label)| (self.config.keys.label(action), label));
            crate::dialog::hint_text(hints)
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(
                    Style::default().fg(if !self.error.is_empty() || worker_error.is_some() {
                        RED
                    } else if !self.warning.is_empty() {
                        YELLOW
                    } else if !self.notice.is_empty() {
                        GREEN
                    } else {
                        MUTED
                    }),
                )
                .wrap(Wrap { trim: true }),
            layout[3],
        );
        match &self.mode {
            Mode::Help => {
                let legend = format!("Displayed hints {hint_action} a row; {} opens it.\n{hint_origin}.\nPreview terminal input inspects agents without leaving the project.\nOpening an agent switches to its exact tmux target; return with tmux switch-client -l.\nMouse: click selects; wheel scrolls the list or preview.\n\n{} green: running   {} yellow: waiting   {} red: approval\n{} blue: idle       {} gray: unknown\n{} purple: Codex    {} teal: pi (omp)\n{} peach: Claude    {} white: OpenCode\n{} blue: Gemini     {} green: Aider\n[Manager] manages a team, listed beneath it\n↳ name: its manager, where not beneath it\n{} muted: only its own alerts and timers reach you\n{} kept: auto-delete never deletes it\n\n{} or {} returns.", self.config.keys.label(Action::Confirm),
                self.icons.get(Icon::Running), self.icons.get(Icon::Input), self.icons.get(Icon::Approval), self.icons.get(Icon::Idle), self.icons.get(Icon::Unknown), self.icons.provider(Provider::Codex).0, self.icons.provider(Provider::Omp).0, self.icons.provider(Provider::Claude).0, self.icons.provider(Provider::OpenCode).0, self.icons.provider(Provider::Gemini).0, self.icons.provider(Provider::Aider).0, self.icons.get(Icon::Muted), self.icons.get(Icon::Kept), self.config.keys.label(Action::Help), self.config.keys.label(Action::Cancel));
                let icon = |icon| self.icons.get(icon);
                let mut legend = legend;
                let at = legend.rfind("\n\n").unwrap_or(legend.len());
                legend.insert_str(
                    at,
                    &format!(
                        "\n{} declared in a project's muxscope.toml: {} paused  {} failed  {} start uncertain\n  {} no longer managed  {} awaiting approval  {} waiting to start\nOn a project: {} file waiting for trust  {} invalid  {} missing",
                        icon(Icon::Declared), icon(Icon::Paused), icon(Icon::Failed), icon(Icon::Uncertain),
                        icon(Icon::Superseded), icon(Icon::Awaiting), icon(Icon::Clock),
                        icon(Icon::Untrusted), icon(Icon::Invalid), icon(Icon::Missing),
                    ),
                );
                let help = self.help_text(frame.area(), &legend);
                self.overlay(frame, "Keys", help, 140);
            }
            Mode::Jump { input, .. } => self.overlay(frame, "Jump", format!("Type the hint beside a visible row: {input}█\n{hint_origin}\n{hint_result} · {} opens · {} cancels", self.config.keys.label(Action::Confirm), self.config.keys.label(Action::Cancel)), 78),
            Mode::Rename(input) => {
                let title = self.rename_subject().map_or_else(|| "Rename".to_owned(), |(subject, _)| format!("Rename {subject}"));
                self.overlay(frame, &title, format!("{input}█\n{} saves · {} clears · {} cancels", self.config.keys.label(Action::Confirm), self.config.keys.label(Action::ClearInput), self.config.keys.label(Action::Cancel)), 78)
            }
            Mode::Name { .. } => self.draw_name(frame),
            Mode::Kill {
                    deletion,
                    machine_plan: _,
                } => {
                let deletion = deletion.clone();
                self.draw_deletion(frame, &deletion);
            }
            Mode::Stop(targets) => {
                let targets = targets.clone();
                self.draw_stop(frame, &targets);
            }
            Mode::Absorb { .. } | Mode::Release(_) => self.draw_team(frame),
            Mode::ProjectFile(_) => self.draw_project_file(frame),
            Mode::FileInfo(_) => self.draw_file_info(frame),
            _ => {}
        }
        // Small dialogs float over the chooser they were opened from.
        if let Some(dialog) = &self.session_dialog {
            dialog.draw(frame, &self.config.keys);
        } else if let Some(dialog) = &self.launch_dialog {
            dialog.draw(frame, &self.config.keys);
        } else if let Some(dialog) = &self.team_dialog {
            dialog.draw(frame, &self.config.keys);
        }
    }

    /// The tree, the projects, or the selected project's agents, in `rect`.
    fn draw_list(&mut self, frame: &mut Frame, rect: Rect, panel: Panel, compact: bool) {
        let active =
            self.focus == Focus::Tree && self.interaction.is_none() && self.list_panel() == panel;
        let project = self.current_project();
        // While its agents have the selection, their project stays marked.
        let context = project.filter(|_| panel == Panel::Projects && !active);
        let list = self.list_rows(panel);
        let name = project.map_or("Agents", |project| self.rows[project].label.as_str());
        let title = if compact {
            let filter = if self.attention_only {
                format!(" {}", self.icons.get(Icon::Input))
            } else {
                match self.agent_filter {
                    View::All => String::new(),
                    View::Agents => " · agents".into(),
                    provider => {
                        format!(" {}", self.icons.provider(provider.provider().unwrap()).0)
                    }
                }
            };
            let name = match panel {
                Panel::Tree => "Sessions",
                Panel::Projects => "Projects",
                _ => name,
            };
            format!(" {}{filter} ", clean(name))
        } else {
            let marked = if panel == Panel::Projects {
                project
            } else {
                Some(self.selected)
            };
            let position = list
                .iter()
                .position(|i| Some(*i) == marked)
                .map_or(0, |position| position + 1);
            let name = match panel {
                Panel::Tree => "Projects / tabs / panes".to_owned(),
                Panel::Projects => "Projects".to_owned(),
                _ => format!("{} · tabs / panes", clean(name)),
            };
            format!(" {name}  {position}/{} ", list.len())
        };
        let mut block = Block::default()
            .borders(if compact { Borders::TOP } else { Borders::ALL })
            .border_style(Style::default().fg(if active { BLUE } else { Color::Rgb(69, 71, 90) }))
            .title(title);
        if compact {
            let keys = &self.config.keys;
            let help = keys.label(Action::Help);
            let focus = if self.history_shown() {
                keys.label(Action::FocusHistory)
            } else {
                String::new()
            };
            // The projects view's one list says how to reach the other.
            let other = match panel {
                Panel::Projects => format!("{} ", keys.first_label(Action::Confirm)),
                Panel::Agents => format!("{} ", keys.first_label(Action::Collapse)),
                _ => String::new(),
            };
            let shortcuts = if self.selected_entry().is_some_and(|entry| entry.exited) {
                format!(
                    " {} restore {} delete {help} ",
                    keys.label(Action::Confirm),
                    keys.label(Action::Close),
                )
            } else {
                format!(" {other}{focus} {help} ")
            };
            // Don't let lengthy user bindings displace the list title on a phone.
            if Span::raw(&shortcuts).width() + 20 <= rect.width as usize {
                block = block.title_top(Line::from(shortcuts).right_aligned());
            }
        }
        let area = block.inner(rect);
        if panel == Panel::Projects {
            self.projects_area = area;
            self.projects_height = area.height as usize;
        } else {
            self.tree_area = area;
            self.height = area.height as usize;
        }
        self.keep_visible();
        frame.render_widget(block, rect);
        let offset = if panel == Panel::Projects {
            self.projects_offset
        } else {
            self.offset
        };
        let jump_hints = self.jump_hints();
        // Each row one level beneath its parent: a manager's members beneath it.
        let mut depths: HashMap<&str, usize> = HashMap::new();
        for row in &self.rows {
            let depth = row
                .parent
                .as_deref()
                .and_then(|parent| depths.get(parent))
                .map_or(
                    match row.kind {
                        Kind::Session => 0,
                        Kind::Window => 1,
                        Kind::Pane => 2,
                    },
                    |depth| depth + 1,
                );
            depths.insert(&row.key, depth);
        }
        // The agents list starts a level down, beneath its project.
        let base = usize::from(panel == Panel::Agents);
        // Each project's agents by state, beside its name.
        let counts: HashMap<usize, [usize; STATES.len() + 1]> = if panel == Panel::Projects {
            list.iter()
                .map(|&index| (index, self.project_counts(index)))
                .collect()
        } else {
            HashMap::new()
        };
        let count_icons: Vec<(&str, Color)> = STATES
            .iter()
            .map(|state| (self.icons.state(*state), color(*state)))
            .chain([(self.icons.get(Icon::Exited), MUTED)])
            .collect();
        for (visible, &index) in list
            .iter()
            .skip(offset)
            .take(usize::from(area.height))
            .enumerate()
        {
            let row = &self.rows[index];
            let selected = active && self.selected == index;
            let p = row.pane.and_then(|index| self.panes.get(index));
            let state = states(row, &self.panes, &self.unplaced).min_by_key(|s| s.priority());
            let indent = " ".repeat(
                depths[row.key.as_str()].saturating_sub(base) * if compact { 1 } else { 2 },
            );
            let arrow = if panel == Panel::Projects {
                ""
            } else if row.kind == Kind::Pane
                || row.archive.is_some()
                || row.hostless().is_some()
                || row.key.starts_with("cron:")
                || row.key.starts_with(crate::project_file_ui::ROW_PREFIX)
            {
                self.icons.get(Icon::Pane)
            } else if self.is_expanded(&row.key) {
                self.icons.get(Icon::Expanded)
            } else {
                self.icons.get(Icon::Collapsed)
            };
            let tag = if self.tags.contains(&row.key) {
                self.icons.get(Icon::Tagged)
            } else {
                " "
            };
            let hint = if active {
                jump_hints.label(offset + visible)
            } else {
                String::new()
            };
            // The projects list has no fold to show.
            let arrow = if arrow.is_empty() {
                String::new()
            } else {
                format!("{arrow} ")
            };
            let marker = if selected {
                self.icons.get(Icon::Selected)
            } else {
                " "
            };
            let prefix = if compact {
                format!(
                    "{marker}{hint:>2} {}{indent}{arrow}",
                    if self.tags.contains(&row.key) {
                        tag
                    } else {
                        ""
                    }
                )
            } else {
                format!("{marker} {hint:>2} {tag} {indent}{arrow}")
            };
            let available = area.width.saturating_sub(prefix.chars().count() as u16);
            // Open personal tasks filed under this project.
            let tasks = self
                .hub
                .list()
                .filter(|_| row.kind == Kind::Session)
                .map(|list| list.open_in(&row.label))
                .filter(|count| *count > 0)
                .map(|count| {
                    Span::styled(
                        format!("{} {count}  ", self.icons.get(Icon::Task)),
                        Style::default().fg(MUTED),
                    )
                });
            let label_width = if compact {
                available
            } else {
                (available / 2).min(48)
            };
            // A folder keeps its end, the project's own name, when cut.
            let room = usize::from(available.saturating_sub(label_width))
                .saturating_sub(tasks.as_ref().map_or(0, |span| span.width()));
            let mut suffix: Line = match (p, row.kind, row.agents.first()) {
                (Some(p), _, _) if !p.dead => {
                    clean(&crate::dialog::short_path(&p.cwd, room)).into()
                }
                (None, Kind::Window, Some(&index)) => clean(&crate::dialog::short_path(
                    &self.unplaced[index].agent.cwd,
                    room,
                ))
                .into(),
                _ => "exited".into(),
            };
            if let Some(tasks) = tasks.clone() {
                suffix.spans.insert(0, tasks);
            }
            let label = if compact && row.kind == Kind::Window && p.is_some_and(|p| p.window_active)
            {
                row.label
                    .strip_suffix(&format!(" {}", self.icons.get(Icon::Active)))
                    .unwrap_or(&row.label)
            } else {
                &row.label
            };
            let rect = Rect::new(area.x, area.y + visible as u16, area.width, 1);
            let style = if selected {
                Style::default().bg(Color::Rgb(49, 50, 68)).fg(FG).bold()
            } else if context == Some(index) {
                Style::default().bg(Color::Rgb(40, 41, 58)).fg(FG)
            } else {
                Style::default().fg(FG)
            };
            frame.render_widget(Block::default().style(style), rect);
            frame.render_widget(
                Paragraph::new(prefix).style(style.fg(if selected { BLUE } else { MUTED })),
                rect,
            );
            if let Some(counts) = counts.get(&index) {
                // The name, then each state it has: the count, then the
                // state's icon, as the HUD colors it.
                let mut cells = Vec::new();
                for (count, (icon, color)) in counts.iter().zip(&count_icons) {
                    if *count > 0 {
                        cells.push(Span::raw("  "));
                        cells.push(Span::styled(format!("{count} "), FG));
                        cells.push(Span::styled(*icon, *color));
                    }
                }
                let label = clean(label);
                // The name keeps some room; the counts give up their end first.
                let counts_width = Line::from(cells.clone()).width() as u16;
                let name_width = (Span::raw(&label).width() as u16).min(
                    available
                        .saturating_sub(counts_width)
                        .max(available.min(10)),
                );
                let live = counts[..STATES.len()].iter().any(|count| *count > 0);
                let mut spans = vec![Span::styled(
                    fit(&label, name_width),
                    if live || p.is_some() { BLUE } else { MUTED },
                )];
                // The project runs its agents in a machine.
                if self.row_has_machine(row) {
                    spans.push(Span::styled(
                        format!(" {}", self.icons.get(Icon::Machine)),
                        MACHINE,
                    ));
                    // Another person's, with this person's role; or this
                    // person's, with how many people see some of it.
                    if let Some(role) = received_role(self.row_machines(row)) {
                        spans.push(Span::styled(format!(" {role}"), SHARED));
                    }
                    let given = share_spans(
                        self.row_machines(row)
                            .filter(|machine| machine.shared.is_none()),
                        &self.icons,
                    );
                    if !given.is_empty() {
                        spans.push(Span::raw(" "));
                        spans.extend(given.into_iter().map(|span| {
                            Span::styled(span.content.trim_end().to_owned(), span.style)
                        }));
                    }
                }
                spans.extend(self.file_span(row));
                spans.append(&mut cells);
                if let Some(tasks) = tasks {
                    spans.push(Span::raw("  "));
                    spans.push(tasks);
                }
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + rect.width - available, rect.y, available, 1),
                );
                continue;
            }
            if let Some(file) = self.file_of_row(row) {
                let mut spans = vec![Span::styled(
                    format!("{} muxscope.toml  ", self.icons.get(Icon::Declared)),
                    FG,
                )];
                let color = match file.icon() {
                    Some(icon) => {
                        let color = if matches!(icon, Icon::Invalid) {
                            RED
                        } else {
                            YELLOW
                        };
                        spans.push(Span::styled(format!("{} ", self.icons.get(icon)), color));
                        color
                    }
                    None => MUTED,
                };
                spans.push(Span::styled(file.summary(), color));
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if row.key.starts_with("cron:") || row.key.ends_with(PAST_SCHEDULES) {
                frame.render_widget(
                    Paragraph::new(fit(&clean(label), available)).style(style.fg(
                        if row.key.ends_with(PAST_SCHEDULES) {
                            MUTED
                        } else {
                            YELLOW
                        },
                    )),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if let Some((_, agent)) = self.placeholder(row) {
                let (glyph, provider_color) = self.icons.provider(agent.provider_kind());
                let mut badges = self.declared_badges(agent.state, agent.reason.as_deref());
                if agent.manages {
                    badges.push_str(self.icons.get(Icon::Manager));
                    badges.push(' ');
                }
                let spans = vec![
                    Span::styled(format!("{glyph} "), Style::default().fg(provider_color)),
                    Span::styled(badges, Style::default().fg(MUTED)),
                    Span::styled(clean(label), Style::default().fg(MUTED)),
                ];
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if let Some(archive) = row.archive {
                let (provider, _) = self
                    .icons
                    .provider(Provider::parse(&self.history[archive].provider));
                let muted = if self.row_muted(row) {
                    format!(" {}", self.icons.get(Icon::Muted))
                } else {
                    String::new()
                };
                let kept = if self.row_kept(row) {
                    format!(" {}", self.icons.get(Icon::Kept))
                } else {
                    String::new()
                };
                let deletes = self
                    .deletes_in(&self.history[archive])
                    .map(|deletes| format!(" · {deletes}"))
                    .unwrap_or_default();
                let label = clean(label);
                let (place, name, _) = self.label_parts(row, &label);
                let declared = self
                    .row_declared(row)
                    .map(|mark| {
                        format!(
                            " {}",
                            self.declared_badges(&mark.state, mark.reason.as_deref())
                                .trim_end()
                        )
                    })
                    .unwrap_or_default();
                let badges = format!("{provider}{muted}{kept}{declared} ");
                let mut spans = vec![Span::raw(fit(&badges, available))];
                spans.extend(self.tagged(
                    (place, name, &format!(" (exited){deletes}")),
                    self.manages(row),
                    self.row_member_tag(row).as_deref(),
                    usize::from(available).saturating_sub(team::width(&badges)),
                    Style::default().fg(MUTED),
                ));
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style.fg(MUTED)),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if state.is_some() {
                let down = row
                    .hostless()
                    .and_then(|index| self.machine(self.unplaced[index].agent.pid))
                    .and_then(machine_state)
                    .is_some();
                let color = match row.kind {
                    Kind::Session => BLUE,
                    _ if down => MUTED,
                    _ => FG,
                };
                let label = clean(label);
                let mut badges = summary(
                    row,
                    &self.panes,
                    &self.unplaced,
                    &self.teams.machines,
                    &self.icons,
                    if compact {
                        &[None, None]
                    } else {
                        &self.large_icons
                    },
                );
                if self.row_muted(row) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Muted)),
                        MUTED,
                    ));
                }
                if self.row_kept(row) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Kept)),
                        KEPT,
                    ));
                }
                if let Some(mark) = self.row_declared(row) {
                    badges.spans.push(Span::styled(
                        self.declared_badges(&mark.state, mark.reason.as_deref()),
                        MUTED,
                    ));
                }
                // A project's file mark sits right after its name, never
                // among the agents' icons.
                let file = self.file_span(row);
                let file_width = file.as_ref().map_or(0, |span| span.width() as u16);
                if compact && row.kind == Kind::Session {
                    let badge_width = (badges.width() as u16).min(available / 2);
                    let name_width = available.saturating_sub(badge_width + 1);
                    let x = rect.x + rect.width - available;
                    frame.render_widget(
                        Paragraph::new(Line::from(
                            [Span::styled(
                                fit(&label, name_width.saturating_sub(file_width)),
                                color,
                            )]
                            .into_iter()
                            .chain(file)
                            .collect::<Vec<_>>(),
                        ))
                        .style(style),
                        Rect::new(x, rect.y, name_width, 1),
                    );
                    frame.render_widget(
                        Paragraph::new(badges).style(style),
                        Rect::new(x + available - badge_width, rect.y, badge_width, 1),
                    );
                    continue;
                }
                let room = available.saturating_sub(badges.width() as u16);
                let mut badges = badges.spans;
                let spans = if row.kind == Kind::Session {
                    let mut spans = vec![Span::styled(label, color)];
                    spans.extend(file);
                    spans.push(Span::raw("  "));
                    spans.append(&mut badges);
                    spans.extend(tasks.map(|tasks| tasks.style(Style::default().fg(MUTED))));
                    spans
                } else {
                    // Reserve the start of every agent row for provider and state.
                    // Long titles can truncate; the badges and team tags must
                    // stay visible.
                    badges.extend(self.tagged(
                        self.label_parts(row, &label),
                        self.manages(row),
                        self.row_member_tag(row).as_deref(),
                        usize::from(room),
                        Style::default().fg(color),
                    ));
                    badges
                };
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            let label_rect = Rect::new(rect.x + (rect.width - available), rect.y, label_width, 1);
            let file = self.file_span(row);
            let file_width = file.as_ref().map_or(0, |span| span.width() as u16);
            frame.render_widget(
                Paragraph::new(Line::from(
                    [Span::raw(fit(
                        &clean(label),
                        label_width.saturating_sub(file_width),
                    ))]
                    .into_iter()
                    .chain(file)
                    .collect::<Vec<_>>(),
                ))
                .style(style.fg(if p.is_none() {
                    MUTED
                } else if row.kind == Kind::Session {
                    BLUE
                } else {
                    FG
                })),
                label_rect,
            );
            let remaining = Rect::new(
                label_rect.right(),
                rect.y,
                available.saturating_sub(label_width),
                1,
            );
            frame.render_widget(Paragraph::new(suffix).style(style.fg(MUTED)), remaining);
        }
        if list.is_empty() {
            frame.render_widget(
                Paragraph::new(if panel == Panel::Agents && !self.rows.is_empty() {
                    // Members listed beneath a manager in another project.
                    let elsewhere = project.is_some_and(|project| {
                        let row = &self.rows[project];
                        row_agents(row, &self.panes, &self.unplaced)
                            .next()
                            .is_some()
                    });
                    let searched = matches!(self.search_scope, Some(SearchScope::Agents(_)))
                        && !self.query.trim().is_empty();
                    if searched {
                        if compact {
                            "No matches"
                        } else {
                            " Nothing in this project matches."
                        }
                        .into()
                    } else if compact {
                        if elsewhere {
                            "With their manager"
                        } else {
                            "No agents"
                        }
                        .into()
                    } else if elsewhere {
                        " Its agents are listed beneath their manager's.".into()
                    } else {
                        format!(
                            " No agents in this project. {} starts one.",
                            self.config.keys.label(Action::NewAgent)
                        )
                    }
                } else if compact {
                    "No matches".into()
                } else if self.hidden_matches && self.attention_only {
                    // Esc would also clear the search that found them.
                    format!(
                        " Nothing waiting matches. {} shows every agent.",
                        self.config.keys.label(Action::Attention)
                    )
                } else if self.hidden_matches {
                    format!(
                        " Only other views match. {} cycles views; All lists every session.",
                        self.config.keys.label(Action::CycleView)
                    )
                } else {
                    format!(
                        " No matching sessions or panes. Press {} to clear filters.",
                        self.config.keys.label(Action::Cancel)
                    )
                })
                .style(Style::default().fg(MUTED)),
                area,
            );
        }
    }

    /// The selected pane's terminal, live, in `rect`.
    fn draw_preview(&mut self, frame: &mut Frame, rect: Rect, compact: bool) {
        // A project file that needs the owner, or a declared agent not running
        // yet, shows why in place of a terminal.
        if self.interaction.is_none()
            && let Some(lines) = self.selection_detail()
        {
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(69, 71, 90)))
                .title(" Project file ");
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            self.preview_area = inner;
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .style(Style::default().fg(FG)),
                inner,
            );
            return;
        }
        let selected = self.selected_pane().cloned();
        let title = selected
            .as_ref()
            .map(|p| {
                if self.interaction.is_some() {
                    format!(
                        " Terminal · {} · {} return ",
                        p.id,
                        self.preview_return_keys()
                    )
                } else {
                    format!(" Preview · {} ", p.id)
                }
            })
            .unwrap_or_else(|| " Preview ".into());
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if self.interaction.is_some() {
                GREEN
            } else {
                Color::Rgb(69, 71, 90)
            }))
            .title(title);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let pieces = Layout::vertical([
            Constraint::Length(if compact { 0 } else { 2 }),
            Constraint::Min(1),
        ])
        .split(inner);
        if let Some(p) = &selected {
            let title = titles(p.agents.iter());
            // One agent's pane carries its team's tags; the preview shows it alone.
            let key = match p.agents.as_slice() {
                [agent] => self.teams.key(agent).unwrap_or_default().to_owned(),
                _ => String::new(),
            };
            let name = clean(if title.is_empty() { &p.title } else { &title });
            let spans = self.tagged(
                ("", &name, ""),
                self.teams.managers.contains(&key),
                self.teams.member_tag(&key).as_deref(),
                usize::from(pieces[0].width),
                Style::default().fg(BLUE),
            );
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(spans),
                    Line::raw(clean(&crate::dialog::short_path(
                        &p.cwd,
                        usize::from(pieces[0].width),
                    ))),
                ])
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
        }
        self.preview_area = pieces[1];
        let machine = selected
            .is_none()
            .then(|| self.selected_machine().cloned())
            .flatten();
        if let (None, Some(found), Some(machine)) = (&selected, self.selected_hostless(), &machine)
        {
            let agent = &found.agent;
            let state = match machine.state {
                // The sharer's Muxscope, not the machine, is what does not answer.
                _ if machine.shared.as_ref().is_some_and(|shared| {
                    shared.state == muxscope_protocol::SharedState::Unreachable
                }) =>
                {
                    format!(
                        " · {}'s Muxscope is not reachable",
                        machine
                            .shared
                            .as_ref()
                            .map_or("", |shared| shared.by.as_str())
                    )
                }
                muxscope_protocol::MachineState::Running => String::new(),
                muxscope_protocol::MachineState::Stopped => " · stopped".into(),
                muxscope_protocol::MachineState::Unreachable => " · unreachable".into(),
                muxscope_protocol::MachineState::Unavailable => " · unavailable".into(),
            };
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "{}{}\n{} machine {}{state}",
                    if agent.title.is_empty() {
                        agent.provider.as_str()
                    } else {
                        &agent.title
                    },
                    share_line(machine, &self.icons),
                    self.icons.get(Icon::Machine),
                    machine.name,
                )))
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
        } else if let (None, Some(found)) = (&selected, self.selected_hostless()) {
            let agent = &found.agent;
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "{}\n{}",
                    if agent.title.is_empty() {
                        agent.provider.as_str()
                    } else {
                        &agent.title
                    },
                    crate::dialog::short_path(&agent.cwd, usize::from(pieces[0].width))
                )))
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "Runs outside tmux · {} · pid {}\n{} {}\n\n{} switches to its terminal window on Hyprland.",
                    agent.provider,
                    agent.pid,
                    agent.state.label(),
                    agent.detail,
                    self.config.keys.label(Action::Confirm)
                )))
                .wrap(ratatui::widgets::Wrap { trim: false })
                .style(Style::default().fg(MUTED)),
                pieces[1],
            );
        }
        if selected.is_some() || machine.is_some() {
            if let Some(preview) = &self.preview {
                let viewport = preview.viewport(&mut self.preview_scroll, pieces[1]);
                frame.render_widget(
                    tui_term::widget::PseudoTerminal::new(&viewport).style(crate::preview::style()),
                    pieces[1],
                );
                let (height, width) = preview.size();
                let position = format!(
                    " {width}×{height} · {},{} {} ",
                    self.preview_scroll.col + 1,
                    self.preview_scroll.row + 1,
                    if self.preview_scroll.follow {
                        self.icons.get(Icon::Follow)
                    } else {
                        self.icons.get(Icon::Pan)
                    }
                );
                frame.render_widget(
                    Paragraph::new(position).style(Style::default().fg(MUTED)),
                    Rect::new(
                        rect.x + 1,
                        rect.bottom().saturating_sub(1),
                        rect.width.saturating_sub(2),
                        1,
                    ),
                );
            } else {
                frame.render_widget(
                    Paragraph::new(clean(crate::machines_ui::refusal(&self.preview_error)))
                        .style(Style::default().fg(MUTED)),
                    pieces[1],
                );
            }
        }
    }

    fn draw_deletion(&mut self, frame: &mut Frame, deletion: &Deletion) {
        let area = frame.area();
        let width = self.overlay_width(area, 84);
        let mut lines = deletion_lines(
            deletion,
            &self.icons,
            &self.panes,
            &self.teams,
            usize::from(width.saturating_sub(4)),
        );
        // The worker pauses a declared agent the owner closes or deletes.
        let declared = deletion
            .entries
            .iter()
            .filter(|(entry, _)| self.teams.declared.contains_key(&self.conversation(entry)))
            .count();
        if declared > 0 {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!(
                    "{} {declared} declared in a project's muxscope.toml: {} until you start {} again; a deleted conversation starts fresh.",
                    self.icons.get(Icon::Paused),
                    if declared == 1 { "it pauses" } else { "they pause" },
                    if declared == 1 { "it" } else { "them" },
                ),
                Style::default().fg(YELLOW),
            ));
        }
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let lines = paragraph.line_count(width.saturating_sub(4)) as u16;
        let height = lines.saturating_add(5).min(area.height);
        let inner =
            crate::dialog::modal_colored(frame, &deletion_title(deletion), width, height, RED);
        let areas = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.help_max_scroll = lines.saturating_sub(areas[1].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[1]);
        let keys = &self.config.keys;
        let mut hints = vec![
            (
                keys.label(Action::Confirm),
                if deletion.entries.is_empty() {
                    "close"
                } else {
                    "delete"
                },
            ),
            (keys.label(Action::Cancel), "cancel"),
        ];
        if self.help_max_scroll > 0 {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::PageUp),
                    keys.label(Action::PageDown)
                ),
                "scroll",
            ));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[2]);
    }

    fn overlay_width(&self, area: Rect, max_width: u16) -> u16 {
        if self.config.compact.active(area.width, area.height) {
            area.width.min(max_width)
        } else {
            area.width.saturating_sub(4).min(max_width)
        }
    }

    /// Shortcuts grouped by purpose, in two columns when there is room, then the legend.
    fn help_text(&self, area: Rect, legend: &str) -> Text<'static> {
        let inner = usize::from(self.overlay_width(area, 140).saturating_sub(4));
        let sections = self.config.keys.sections();
        let key_width = sections
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|(key, _)| Span::raw(key.as_str()).width()))
            .max()
            .unwrap_or(0)
            .min(16);
        let two = inner >= 90;
        let column = if two { (inner - 3) / 2 } else { inner };
        let aligned = column >= key_width + 14;
        let render = |(title, rows): &(&str, Vec<(String, &str)>)| {
            let mut lines = vec![Line::styled(
                title.to_uppercase(),
                Style::default().fg(Color::Rgb(203, 166, 247)).bold(),
            )];
            for (key, description) in rows {
                if !aligned {
                    lines.push(Line::from(vec![
                        Span::styled(key.clone(), Style::default().fg(BLUE).bold()),
                        Span::styled(format!("  {description}"), Style::default().fg(FG)),
                    ]));
                    continue;
                }
                // Wrap descriptions inside their column, under the description.
                let room = column - key_width - 2;
                let mut chunks = vec![String::new()];
                for word in description.split(' ') {
                    let last = chunks.last_mut().unwrap();
                    if !last.is_empty() && Span::raw(last.as_str()).width() + 1 + word.len() > room
                    {
                        chunks.push(word.to_owned());
                    } else {
                        if !last.is_empty() {
                            last.push(' ');
                        }
                        last.push_str(word);
                    }
                }
                for (index, chunk) in chunks.into_iter().enumerate() {
                    let key = if index == 0 { key.as_str() } else { "" };
                    let pad = key_width.saturating_sub(Span::raw(key).width());
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{key}{}", " ".repeat(pad)),
                            Style::default().fg(BLUE).bold(),
                        ),
                        Span::styled(format!("  {chunk}"), Style::default().fg(FG)),
                    ]));
                }
            }
            lines.push(Line::raw(""));
            lines
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        if two {
            let left: Vec<_> = [0, 1, 5]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            let right: Vec<_> = [2, 3, 4]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            for index in 0..left.len().max(right.len()) {
                let mut spans = left.get(index).cloned().unwrap_or_default().spans;
                let used: usize = spans.iter().map(Span::width).sum();
                spans.push(Span::raw(" ".repeat(column.saturating_sub(used) + 3)));
                spans.extend(right.get(index).cloned().unwrap_or_default().spans);
                lines.push(Line::from(spans));
            }
        } else {
            lines.extend(sections.iter().flat_map(render));
        }
        lines.extend(
            legend
                .lines()
                .map(|line| Line::styled(line.to_owned(), Style::default().fg(MUTED))),
        );
        Text::from(lines)
    }

    /// The agent's new name being typed, over the tree or the overview.
    fn draw_name(&mut self, frame: &mut Frame) {
        let Mode::Name { input, .. } = &self.mode else {
            return;
        };
        let text = format!(
            "{input}█\nEvery app shows this name; saved empty, the agent's own title returns.\n{} saves · {} clears · {} cancels",
            self.config.keys.label(Action::Confirm),
            self.config.keys.label(Action::ClearInput),
            self.config.keys.label(Action::Cancel)
        );
        self.overlay(frame, "Rename agent", text, 78);
    }

    fn overlay<'a>(
        &mut self,
        frame: &mut Frame,
        title: &str,
        content: impl Into<Text<'a>>,
        max_width: u16,
    ) {
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let w = self.overlay_width(area, max_width);
        let paragraph = Paragraph::new(content).wrap(Wrap { trim: false });
        let lines = paragraph
            .line_count(w.saturating_sub(4))
            .min(u16::MAX as usize) as u16;
        let h = lines
            .saturating_add(2)
            .min(area.height.saturating_sub(if compact { 0 } else { 2 }));
        if matches!(self.mode, Mode::Help) {
            self.help_max_scroll = lines.saturating_sub(h.saturating_sub(2));
            self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        }
        let rect = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        // Help longer than the screen says how far it has been read.
        let position = (matches!(self.mode, Mode::Help) && self.help_max_scroll > 0).then(|| {
            let shown = (self.help_scroll + h.saturating_sub(2)).min(lines);
            let more = if self.help_scroll < self.help_max_scroll {
                format!("{} more · ", self.config.keys.label(Action::Down))
            } else {
                String::new()
            };
            Line::styled(
                format!(" {more}{shown}/{lines} "),
                Style::default().fg(MUTED),
            )
            .right_aligned()
        });
        frame.render_widget(Clear, rect);
        let mut block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .padding(ratatui::widgets::Padding::horizontal(1))
            .title(Line::styled(
                format!(" {title} "),
                Style::default().fg(BLUE).bold(),
            ))
            .border_style(Style::default().fg(BLUE));
        if let Some(position) = position {
            block = block.title_bottom(position);
        }
        frame.render_widget(
            paragraph
                .scroll((
                    if matches!(self.mode, Mode::Help) {
                        self.help_scroll
                    } else {
                        0
                    },
                    0,
                ))
                .block(block)
                .style(Style::default().fg(FG).bg(BG))
                .wrap(Wrap { trim: false }),
            rect,
        );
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
fn place_agents(panes: &mut [Pane], listed: &[serde_json::Value]) -> Vec<Discovered> {
    let mut unplaced = Vec::new();
    for value in listed {
        let Ok(agent) = serde_json::from_value::<crate::codex::Agent>(value.clone()) else {
            continue;
        };
        let pane = value["pane"].as_str().unwrap_or_default();
        // A machine agent is never a host pane's, whatever it says.
        if pane.is_empty() || crate::machines_ui::is_handle(agent.pid) {
            unplaced.push(Discovered::listed(agent));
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

/// Schedules, the worker's state, and recent runs, as the worker sees them.
fn worker_schedules(socket: &std::path::Path) -> Result<crate::scheduling::Snapshot> {
    let value = crate::server::shared(socket)?.call("schedule_snapshot", serde_json::json!({}))?;
    Ok(crate::scheduling::Snapshot {
        records: serde_json::from_value(value["records"].clone())?,
        running: value["running"] == true,
        runs: serde_json::from_value(value["runs"].clone())?,
    })
}

/// Restores an exited conversation through the worker's `resume_agent`, which
/// revalidates the exact entry and claims it once before launching.
/// What deleting a machine conversation shows, and the plan that goes back:
/// the worker's `plan_history_deletion` answer is `{machine, inner, host}`,
/// the machine's own plan with the host's topics and chats as a [`Deletion`].
fn machine_deletion(
    planned: &serde_json::Value,
    entry: &crate::history::Entry,
) -> Result<(Deletion, serde_json::Value)> {
    let mut deletion: Deletion = serde_json::from_value(planned["plan"]["host"].clone())
        .context("The worker's plan has no host part to confirm")?;
    anyhow::ensure!(
        deletion.only_one_conversation(),
        "The worker planned more than this conversation"
    );
    // Shown as the chooser lists it; the worker's own plan is what is sent.
    deletion.entries[0].0 = entry.clone();
    let places = planned["topics"].as_array().cloned().unwrap_or_default();
    deletion.places = deletion.entries[0]
        .1
        .iter()
        .cloned()
        .zip(places.iter().map(|place| crate::lifecycle::Place {
            platform: place["platform"].as_str().unwrap_or_default().to_owned(),
            name: place["name"].as_str().unwrap_or_default().to_owned(),
        }))
        .collect();
    Ok((deletion, planned["plan"].clone()))
}

/// The worker call a confirmed deletion makes. A machine conversation goes
/// only as the worker's own plan (`delete_history`), which deletes it inside
/// its machine; `delete_selection` deletes only here, so it never carries one.
fn deletion_request(
    deletion: &Deletion,
    machine_plan: Option<&serde_json::Value>,
) -> Result<(&'static str, serde_json::Value)> {
    match machine_plan {
        Some(plan) => Ok(("delete_history", serde_json::json!({ "plan": plan }))),
        None => {
            anyhow::ensure!(
                !deletion
                    .entries
                    .iter()
                    .any(|(entry, _)| crate::machines_ui::is_handle(entry.pid)),
                "A machine's conversation is deleted on its own, inside its machine; select it alone."
            );
            Ok(("delete_selection", serde_json::json!({ "plan": deletion })))
        }
    }
}

fn restore(
    socket: &std::path::Path,
    server_key: &str,
    entry: &crate::history::Entry,
) -> Result<TerminalRef> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    let receipt = server.call("resume_agent", serde_json::json!({"id": id}))?;
    restored(&receipt, |key| {
        crate::machines_ui::focus(socket, server_key, key)
    })
}

/// Resumes a conversation another person shares, in their machine, through
/// the worker, which forwards it to theirs. Nothing here shows it: it is
/// listed once it starts.
fn resume_shared(socket: &std::path::Path, entry: &crate::history::Entry) -> Result<()> {
    let server = crate::server::shared(socket)?;
    let id = history_id(&server, entry)?;
    server.call("resume_agent", serde_json::json!({"id": id}))?;
    Ok(())
}

/// The worker's id for a history entry on `server`'s connection.
fn history_id(server: &crate::server::Server, entry: &crate::history::Entry) -> Result<String> {
    let listed = server.call("list_history", serde_json::json!({}))?;
    let mut entries = listed["entries"].as_array().cloned().unwrap_or_default();
    // Machine conversations match by their handles, as the chooser lists them.
    crate::machines_ui::assign(&mut entries);
    entries
        .iter()
        .find(|value| {
            serde_json::from_value::<crate::history::Entry>(serde_json::Value::clone(value))
                .is_ok_and(|found| {
                    found.agent_key() == entry.agent_key() && found.session_id == entry.session_id
                })
        })
        .and_then(|value| value["id"].as_str())
        .context("This conversation is no longer in the worker's history")
        .map(str::to_owned)
}

/// Where a `resume_agent` receipt says the conversation resumed. One resumed
/// in its machine opens through `open_machine`, the worker's
/// `focus_machine_agent`: the receipt's `server_key`, `target`, and `pane`
/// are the machine's own, never a place here.
fn restored(
    receipt: &serde_json::Value,
    open_machine: impl FnOnce(&str) -> Result<TerminalRef>,
) -> Result<TerminalRef> {
    if receipt["machine"].is_object() {
        if let Some(key) = receipt["process_key"].as_str() {
            return open_machine(key);
        }
        // Not listed yet: the host attach pane the receipt names, as the machine last selected it.
        anyhow::ensure!(
            receipt["target"]
                .as_str()
                .is_some_and(|target| !target.is_empty()),
            "It resumed in its machine, which has no attach pane open here yet"
        );
    }
    let field = |key: &str| {
        receipt[key]
            .as_str()
            .map(str::to_owned)
            .with_context(|| format!("Restore receipt has no {key}"))
    };
    Ok(TerminalRef::new(field("server_key")?, field("target")?))
}

/// Stops each agent through the core's guarded shutdown, the same one the app
/// and Telegram use: exact identity, no open question or approval, one SIGTERM,
/// and confirmed exit. Nothing is retried.
fn stop_agents(hosts: &Hosts, targets: Vec<StopTarget>) -> mpsc::Receiver<(bool, String)> {
    let (sender, receiver) = mpsc::channel();
    let socket = hosts.socket().to_path_buf();
    std::thread::spawn(move || {
        let result = (|| -> Result<(bool, String)> {
            let control = crate::server::shared(&socket)?;
            let listed = control.call("list_agents", serde_json::json!({}))?;
            // Record restorable metadata before any process exits.
            control.call("list_history", serde_json::json!({}))?;
            let (mut stopped, mut skipped, mut uncertain) = (0, Vec::new(), Vec::new());
            for target in &targets {
                let name = if target.title.is_empty() {
                    target.provider.to_string()
                } else {
                    clean(&target.title)
                };
                let id = listed["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|agent| match &target.process_key {
                        // A machine agent, by its key; its machine's worker pins it.
                        Some(key) => agent["process_key"] == key.as_str(),
                        None => {
                            agent["pid"] == target.pid
                                && agent["provider"] == target.provider.as_str()
                        }
                    })
                    .and_then(|agent| agent["id"].as_str().map(str::to_owned));
                let Some(id) = id.filter(|_| {
                    target.process_key.is_some()
                        || crate::codex::process_start(target.pid) == target.start
                }) else {
                    skipped.push(name);
                    continue;
                };
                match control.call(
                    "close_agent",
                    serde_json::json!({"id": id, "guard_state": true}),
                ) {
                    Ok(receipt) if receipt["terminated"] == true => stopped += 1,
                    Ok(_) => skipped.push(name),
                    Err(_) => uncertain.push(name),
                }
            }
            let mut message = format!(
                "Stopped {stopped} agent{}; conversations stay in history.",
                if stopped == 1 { "" } else { "s" }
            );
            if !skipped.is_empty() {
                message.push_str(&format!(
                    " Left running (question, approval, or changed): {}.",
                    skipped.join(", ")
                ));
            }
            if !uncertain.is_empty() {
                message.push_str(&format!(
                    " Outcome unknown, check before retrying: {}.",
                    uncertain.join(", ")
                ));
            }
            Ok((skipped.is_empty() && uncertain.is_empty(), message))
        })();
        let _ =
            sender.send(result.unwrap_or_else(|error| (false, format!("Stop failed: {error:#}"))));
    });
    receiver
}

/// Puts `members` in `manager`'s team through the worker, which tells the
/// manager. Never retried: a lost connection leaves the outcome unknown.
fn assign_team(
    socket: &std::path::Path,
    manager: TeamAgent,
    members: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let (sender, receiver) = mpsc::channel();
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let keys: Vec<&str> = members.iter().map(|member| member.key.as_str()).collect();
        let result = crate::server::shared(&socket)
            .and_then(|server| {
                server.call(
                    "assign_agents",
                    serde_json::json!({"manager": manager.key, "members": keys}),
                )
            })
            .map(|value| {
                let joined = value["members"].as_array().map_or(0, Vec::len);
                let notice = match joined {
                    0 => format!("The tagged agents were already {}'s team.", manager.name),
                    1 => format!("{} now manages 1 more agent.", manager.name),
                    n => format!("{} now manages {n} more agents.", manager.name),
                };
                let warning = value["notice_error"]
                    .as_str()
                    .filter(|_| value["notified"] != true)
                    .map(|reason| format!("It was not told: {reason}."));
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            });
        let _ = sender.send(result);
    });
    receiver
}

/// Releases `agents` from their teams through the worker, which tells each
/// manager that keeps its team. Never retried.
/// What a mute did: the conversations it changed and whether they are
/// muted now, or why it failed.
type MuteOutcome = Result<(Vec<String>, bool), String>;

fn mute_agents(
    socket: &std::path::Path,
    keys: Vec<String>,
    muted: bool,
) -> mpsc::Receiver<MuteOutcome> {
    let (sender, receiver) = mpsc::channel();
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let result = crate::server::shared(&socket)
            .and_then(|server| {
                server.call(
                    "mute_agents",
                    serde_json::json!({"agents": keys, "muted": muted}),
                )
            })
            .map(|value| {
                let agents = value["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                (agents, value["muted"] == true)
            })
            .map_err(|error| format!("Mute failed: {error:#}"));
        let _ = sender.send(result);
    });
    receiver
}

/// What a keep did: the conversations it changed and whether they are kept
/// now, or why it failed.
type KeepOutcome = Result<(Vec<String>, bool), String>;

fn keep_agents(
    socket: &std::path::Path,
    keys: Vec<String>,
    kept: bool,
) -> mpsc::Receiver<KeepOutcome> {
    let (sender, receiver) = mpsc::channel();
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let result = crate::server::shared(&socket)
            .and_then(|server| {
                server.call(
                    "keep_agents",
                    serde_json::json!({"agents": keys, "kept": kept}),
                )
            })
            .map(|value| {
                let agents = value["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|key| key.as_str().map(str::to_owned))
                    .collect();
                (agents, value["kept"] == true)
            })
            .map_err(|error| format!("Keep failed: {error:#}"));
        let _ = sender.send(result);
    });
    receiver
}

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

fn release_team(socket: &std::path::Path, agents: Vec<TeamAgent>) -> mpsc::Receiver<TeamOutcome> {
    let (sender, receiver) = mpsc::channel();
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let keys: Vec<&str> = agents.iter().map(|agent| agent.key.as_str()).collect();
        let result = crate::server::shared(&socket)
            .and_then(|server| server.call("release_agents", serde_json::json!({"agents": keys})))
            .map(|value| {
                let count = |name: &str| value[name].as_array().map_or(0, Vec::len);
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let (released, dismissed) = (count("released"), count("dismissed"));
                let mut parts = Vec::new();
                if dismissed > 0 {
                    parts.push(format!("Dissolved {dismissed} team{}", plural(dismissed)));
                }
                if released > 0 || dismissed == 0 {
                    parts.push(format!(
                        "{released} agent{} left {} manager{}",
                        plural(released),
                        if released == 1 { "its" } else { "their" },
                        plural(released)
                    ));
                }
                let notice = format!("{}.", parts.join("; "));
                let warning = value["notice_error"]
                    .as_str()
                    .filter(|_| value["notified"] != true)
                    .map(|reason| format!("A manager was not told: {reason}."));
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            });
        let _ = sender.send(result);
    });
    receiver
}

fn chooser_ancestor(pid: u32) -> bool {
    let mut current = std::process::id();
    for _ in 0..128 {
        if current == pid {
            return true;
        }
        let Some((parent, _)) = muxscope_protocol::process::info(current) else {
            return false;
        };
        if parent == 0 || parent == current {
            return false;
        }
        current = parent;
    }
    false
}

pub fn run(hosts: Hosts, client: Option<String>, config: Config, overview: bool) -> Result<()> {
    // Capture the invoking context before asynchronous discovery or navigation.
    // An explicit popup client takes precedence over inherited pane variables.
    // The origin is its session name plus the exact active pane, which selects
    // the current agent when its row is visible.
    // Launches started here follow the host the owner is looking through.
    let viewport = hosts.current_viewport(client.as_deref()).ok().flatten();
    let launch_host = viewport
        .as_deref()
        .and_then(|viewport| hosts.innermost_kind(viewport));
    let hosts = hosts.preferring(launch_host.clone());
    let mut initial_project = (|| {
        let pane = match client.as_deref() {
            Some(client) => hosts.innermost(client)?.pane,
            None => hosts.current_pane()?.1,
        };
        let pane = hosts
            .panes()
            .ok()?
            .into_iter()
            .find(|found| found.id == pane)?;
        let name = pane.session_name.clone();
        (!name.is_empty()).then_some(())?;
        // A direct launch's own pane is the chooser, not a useful selection.
        let own = chooser_ancestor(pane.pid);
        Some((
            name,
            (!own).then(|| (pane.session.clone(), pane.id.clone())),
        ))
    })();
    // Register before any worker call: the worker serves schedules, tasks,
    // and the overview only to choosers it knows.
    let chooser = crate::visibility::advertise(hosts.socket(), client.as_deref()).ok();
    let refresh = Duration::from_millis(config.refresh_ms);
    let preview_interval = Duration::from_secs_f64(1.0 / f64::from(config.preview.fps));
    let (sender, receiver) = mpsc::sync_channel(1);
    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let worker_wake = wake_sender.clone();
    let screens_wake = wake_sender.clone();
    let waker = std::task::Waker::from(std::sync::Arc::new(UiWake(wake_sender.clone())));
    let worker_hosts = hosts.clone();
    let history_config = config.history.clone();
    std::thread::spawn(move || {
        // tmux gives the pane tree for navigation; the worker gives the agents
        // in it and their history, reread when it reports a change.
        let mut watcher: Option<crate::server::Server> = None;
        let mut listed: Vec<serde_json::Value> = Vec::new();
        let mut history = Vec::new();
        let mut teams = Teams::default();
        let mut files: Vec<crate::project_file_ui::File> = Vec::new();
        let mut files_error: Option<String> = None;
        let mut read_at: Option<Instant> = None;
        loop {
            let worker = (|| -> Result<()> {
                if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                    watcher = Some(crate::server::watch(
                        worker_hosts.socket(),
                        &[
                            muxscope_protocol::Topic::Agents,
                            muxscope_protocol::Topic::History,
                            muxscope_protocol::Topic::ProjectFiles,
                            muxscope_protocol::Topic::Resync,
                        ],
                    )?);
                    read_at = None;
                }
                let connection = watcher.as_ref().context("No worker connection")?;
                let mut changed = false;
                while connection.next_event(Duration::ZERO)?.is_some() {
                    changed = true;
                }
                if changed || read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(10)) {
                    let agents = connection.call("list_agents", serde_json::json!({}))?;
                    let entries = connection.call(
                        "list_history",
                        serde_json::json!({"limit": history_config.max_entries}),
                    )?;
                    listed = agents["agents"].as_array().cloned().unwrap_or_default();
                    let mut recorded = entries["entries"].as_array().cloned().unwrap_or_default();
                    let mut machines = crate::machines_ui::assign(&mut listed);
                    machines.extend(crate::machines_ui::assign(&mut recorded));
                    teams = Teams::listed(&listed, &recorded);
                    teams.machines = machines;
                    // A worker without project files lists none.
                    if let Ok(listing) = connection.call("project_files", serde_json::json!({})) {
                        // One that does not read back keeps the last, and says so.
                        match crate::project_file_ui::parse(listing) {
                            Ok(listed) => {
                                files = listed;
                                files_error = None;
                            }
                            Err(error) => files_error = Some(error),
                        }
                    }
                    teams.files = files.clone();
                    teams.files_error = files_error.clone();
                    history = machine_entries_exited(&recorded, &listed)
                        .filter_map(|(value, exited)| {
                            let mut entry: crate::history::Entry =
                                serde_json::from_value(value.clone()).ok()?;
                            // Whether it exited is the worker's observation, not stored.
                            entry.exited = exited;
                            Some(entry)
                        })
                        .collect();
                    read_at = Some(Instant::now());
                }
                Ok(())
            })();
            if worker.is_err() {
                // Keep the last agents and history; the header names the problem.
                watcher = None;
            }
            let server = worker_hosts.server_key().unwrap_or_default();
            let result = worker_hosts
                .panes()
                .and_then(|mut panes| {
                    let current = worker_hosts.server_key()?;
                    anyhow::ensure!(
                        !server.is_empty() && server == current,
                        "The tmux server changed while refreshing; waiting for a fresh snapshot."
                    );
                    let unplaced = place_agents(&mut panes, &listed);
                    Ok((panes, unplaced, history.clone(), teams.clone(), server))
                })
                .map_err(|e| e.to_string());
            let schedules_observed_at = Instant::now();
            // The header's one line says what is wrong, not its causes.
            let schedules = worker_schedules(worker_hosts.socket())
                .map(|snapshot| (schedules_observed_at, snapshot))
                .map_err(|e| e.to_string());
            let result = (result, schedules);
            match sender.try_send(result) {
                Ok(()) => {
                    let _ = worker_wake.try_send(());
                }
                Err(mpsc::TrySendError::Disconnected(_)) => break,
                Err(mpsc::TrySendError::Full(_)) => {}
            }
            std::thread::sleep(refresh);
        }
    });
    let hub_config = config.clone();
    let mut hub_receiver = None;
    let mut app = App::new(config);
    app.wake = Some(wake_sender.clone());
    app.hide_exited = load_hide_exited();
    app.file_open = load_file_open();
    // Personal tasks come from the worker, reread when it reports a change. The
    // worker serves the Master's tmux server, so other servers never read them.
    if crate::personal_hub::configured(&hub_config) {
        let (hub_sender, hub_results) = mpsc::sync_channel(1);
        let (refresh, refresh_requests) = mpsc::sync_channel::<()>(1);
        let hub_wake = wake_sender.clone();
        let socket = hosts.socket().to_path_buf();
        std::thread::spawn(move || {
            let mut watcher: Option<crate::server::Server> = None;
            loop {
                let result = (|| {
                    if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                        watcher = Some(crate::server::watch(
                            &socket,
                            &[
                                muxscope_protocol::Topic::Tasks,
                                muxscope_protocol::Topic::Resync,
                            ],
                        )?);
                    }
                    let watcher = watcher.as_ref().context("No worker connection")?;
                    watcher.call("hub_projection", serde_json::json!({}))
                })()
                .map_err(|error| format!("{error:#}"))
                .and_then(|snapshot| crate::tasks_ui::TaskList::parse(&snapshot));
                let failed = result.is_err();
                if hub_sender.send(result).is_err() {
                    break;
                }
                let _ = hub_wake.try_send(());
                // Wait for a change, an edit made here, or a slow fallback.
                let deadline = Instant::now() + Duration::from_secs(if failed { 1 } else { 60 });
                while Instant::now() < deadline {
                    match refresh_requests.try_recv() {
                        Ok(()) => break,
                        Err(mpsc::TryRecvError::Disconnected) => return,
                        Err(mpsc::TryRecvError::Empty) => {}
                    }
                    let Some(connection) = watcher.as_ref().filter(|_| !failed) else {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    };
                    match connection.next_event(Duration::from_millis(200)) {
                        Ok(Some(_)) => break,
                        Ok(None) => {}
                        Err(_) => {
                            watcher = None;
                            break;
                        }
                    }
                }
            }
        });
        app.hub = crate::tasks_ui::Hub::Loading;
        app.hub_refresh = Some(refresh);
        hub_receiver = Some(hub_results);
    }
    let requested_icons = [
        (app.config.large_openai_icon, Icon::Codex, [203, 166, 247]),
        (app.config.large_pi_icon, Icon::Pi, [148, 226, 213]),
    ]
    .map(|(enabled, icon, rgb)| {
        let glyph = app.icons.get(icon);
        if enabled && glyph.chars().count() == 1 {
            Some((glyph.chars().next().unwrap(), rgb))
        } else {
            None
        }
    });
    let (icon_sender, icon_receiver) = mpsc::sync_channel(1);
    if requested_icons.iter().any(Option::is_some) {
        let icon_hosts = hosts.clone();
        let icon_client = client.clone();
        std::thread::spawn(move || {
            let mut renderer = IconRenderer::new(&icon_hosts, icon_client.as_deref()).ok();
            let large_icons = requested_icons.map(|request| {
                let (glyph, rgb) = request?;
                renderer.as_mut()?.prepare(glyph, rgb).ok()
            });
            if icon_sender.send(large_icons).is_ok() {
                let _ = wake_sender.try_send(());
            }
        });
    }
    if overview {
        app.overview = Some(crate::overview_ui::Screen::new(
            hosts.clone(),
            true,
            app.wake.clone(),
        ));
    }
    let mut terminal = ratatui::init();
    let mut native = false;
    let result = (|| -> Result<Option<TerminalRef>> {
        execute!(
            std::io::stdout(),
            event::EnableMouseCapture,
            event::EnableBracketedPaste,
            crossterm::style::Print("\x1b[>4;2m")
        )?;
        let mut events = event::EventStream::new();
        let mut event_context = std::task::Context::from_waker(&waker);
        loop {
            if app.close {
                return Ok(None);
            }
            if let Ok(icons) = icon_receiver.try_recv() {
                app.large_icons = icons.map(|icon| icon.and_then(|icon| icon.start().ok()));
            }
            if let Some(manager) = &mut app.schedule_manager {
                manager.poll();
            }
            if let Some(screen) = &mut app.tasks_screen {
                screen.poll();
            }
            if let Some(screen) = &mut app.overview {
                screen.poll();
            }
            if let Some((clean, message)) = app.stopping.as_ref().and_then(|r| r.try_recv().ok()) {
                if clean {
                    app.notice = message;
                } else {
                    app.error = message;
                }
                app.stopping = None;
            }
            if let Some(outcome) = app.muting.as_ref().and_then(|r| r.try_recv().ok()) {
                match outcome {
                    Ok((agents, muted)) => {
                        let count = agents.len();
                        let plural = if count == 1 { "" } else { "s" };
                        app.notice = if muted {
                            format!(
                                "Muted {count} agent{plural}: only their own alerts and timers reach you."
                            )
                        } else {
                            format!("Unmuted {count} agent{plural}.")
                        };
                        // The worker's change event confirms it; show it now.
                        for key in agents {
                            if muted {
                                app.teams.muted.insert(key);
                            } else {
                                app.teams.muted.remove(&key);
                            }
                        }
                    }
                    Err(error) => app.error = error,
                }
                app.muting = None;
            }
            if let Some(outcome) = app.keeping.as_ref().and_then(|r| r.try_recv().ok()) {
                match outcome {
                    Ok((agents, kept)) => {
                        let count = agents.len();
                        let plural = if count == 1 { "" } else { "s" };
                        let them = if count == 1 { "it" } else { "them" };
                        app.notice = if kept {
                            format!(
                                "Kept {count} conversation{plural}: auto-delete never deletes {them}."
                            )
                        } else {
                            format!("Stopped keeping {count} conversation{plural}.")
                        };
                        for key in agents {
                            if kept {
                                app.teams.kept.insert(key);
                            } else {
                                app.teams.kept.remove(&key);
                            }
                        }
                    }
                    Err(error) => app.error = error,
                }
                app.keeping = None;
            }
            if let Some(changing) = &app.team_change {
                let outcome = match changing.try_recv() {
                    Ok(outcome) => Some(outcome),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                        "The team change's outcome is unknown; check the tree before trying again."
                            .into(),
                    )),
                };
                if let Some(outcome) = outcome {
                    match outcome {
                        Ok((notice, None)) => app.notice = notice,
                        Ok((notice, Some(warning))) => app.warning = format!("{notice} {warning}"),
                        Err(error) => app.error = error,
                    }
                    app.team_change = None;
                }
            }
            while let Some(result) = hub_receiver.as_ref().and_then(|r| r.try_recv().ok()) {
                app.hub = match result {
                    Ok(list) => crate::tasks_ui::Hub::Ready(list),
                    Err(error) => crate::tasks_ui::Hub::Failed(error),
                };
            }
            if let Some(dialog) = &mut app.session_dialog
                && let Some(Ok(target)) = dialog.poll()
            {
                return Ok(Some(target));
            }
            if let Some(dialog) = &mut app.launch_dialog
                && let Some(Ok(target)) = dialog.poll()
            {
                app.launched_target = target.map(|target| target.location());
                // A manager without its brief keeps the dialog open to say so.
                if dialog.manager() && !dialog.warned() {
                    app.notice = "The new manager has its brief.".into();
                }
                if dialog.manager() {
                    app.tags.clear();
                }
                if !dialog.warned() {
                    app.launch_dialog = None;
                }
                app.query.clear();
                app.agent_filter = View::All;
                app.attention_only = false;
                app.focus = Focus::Tree;
            }
            if let Some(dialog) = &mut app.team_dialog
                && let Some(notice) = dialog.poll()
            {
                app.notice = notice;
                app.team_dialog = None;
            }
            if !matches!(
                app.mode,
                Mode::Jump { .. }
                    | Mode::Kill { .. }
                    | Mode::Stop(_)
                    | Mode::Rename(_)
                    | Mode::Name { .. }
                    | Mode::Absorb { .. }
                    | Mode::Release(_)
                    | Mode::ProjectFile(_)
            ) {
                while let Ok((result, schedules)) = receiver.try_recv() {
                    match schedules {
                        Ok((observed_at, snapshot)) => {
                            app.schedules = snapshot.records;
                            app.schedule_runs = snapshot.runs;
                            app.scheduler_running = snapshot.running;
                            if let Some(manager) = &mut app.schedule_manager {
                                manager.refresh(&app.schedules, observed_at);
                            }
                            app.worker_error = None;
                            app.rebuild();
                        }
                        Err(error) => app.worker_error = Some(error),
                    }
                    match result {
                        Ok((panes, unplaced, history, teams, server)) => {
                            app.server = server;
                            app.panes = panes;
                            app.unplaced = unplaced;
                            app.teams = teams;
                            app.update_history(history);
                            if let Some((origin, pane)) = initial_project.take() {
                                let project = app
                                    .panes
                                    .iter()
                                    .find(|pane| pane.session_name == origin)
                                    .map_or(origin.as_str(), Pane::project)
                                    .to_owned();
                                app.origin_project = Some(project.clone());
                                app.rebuild();
                                if let Some(index) = pane
                                    .and_then(|(session, pane)| app.origin_row(&session, &pane))
                                    .or_else(|| {
                                        app.rows.iter().position(|row| {
                                            row.kind == Kind::Session && row.label == project
                                        })
                                    })
                                {
                                    app.selected = index;
                                    app.keep_visible();
                                    // The projects view starts on the project;
                                    // its agents start on the one opened from.
                                    if let Some(project) =
                                        app.current_project().filter(|_| app.projects_view())
                                    {
                                        app.selected = project;
                                        app.keep_visible();
                                    }
                                }
                            }
                            if let Some(target) = app.launched_target.clone()
                                && let Some(index) =
                                    app.panes.iter().position(|pane| pane.location() == target)
                            {
                                app.reveal(index);
                                app.launched_target = None;
                            }
                        }
                        Err(error) => app.error = error,
                    }
                }
            }
            if app.interaction.is_some() && app.selected_pane().is_none() {
                app.interaction = None;
                app.error = "The preview pane closed or restarted.".into();
            }
            let size = terminal.size()?;
            let preview_visible = app.schedule_manager.is_none()
                && app.tasks_screen.is_none()
                && app.overview.is_none()
                && app.preview_visible(size.width, size.height)
                && (app.selected_pane().is_some() || app.selected_machine().is_some())
                && !matches!(app.mode, Mode::Help);
            // The overview's windows show their terminals, captured on its
            // own thread: at the preview's frame rate at full size, slower
            // as blocks, and not at all beneath the screens it opens.
            if let Some(screen) = &app.overview {
                let wanted = if app.schedule_manager.is_none() && app.tasks_screen.is_none() {
                    app.overview_panes()
                } else {
                    Vec::new()
                };
                let interval = if screen.zoom() >= 1.0 {
                    preview_interval
                } else {
                    preview_interval.max(Duration::from_millis(250))
                };
                // Each capture launches a tmux client: at most about forty a second.
                let interval = interval.max(
                    Duration::from_millis(25) * u32::try_from(wanted.len()).unwrap_or(u32::MAX),
                );
                screen.want(wanted, interval);
            }
            let capturing = preview_visible;
            // A machine agent's screen comes from the worker, by its process key.
            let target = preview_visible
                .then(|| {
                    app.selected_pane().map(Pane::location).or_else(|| {
                        app.selected_machine().map(|machine| {
                            TerminalRef::new(MACHINE_PREVIEW.into(), machine.process_key.clone())
                        })
                    })
                })
                .flatten();
            // A machine's screen is the worker's to give, on its own thread: a
            // machine slow to answer never holds the keys up.
            let machine_key = target
                .as_ref()
                .filter(|pane| pane.server == MACHINE_PREVIEW)
                .map(|pane| pane.target.clone());
            if let Some(key) = &machine_key {
                let screens = app.machine_screens.get_or_insert_with(|| {
                    crate::machines_ui::Screens::new(hosts.socket(), screens_wake.clone())
                });
                screens.want(Some((key, preview_interval)));
                let pane = target
                    .clone()
                    .unwrap_or_else(|| TerminalRef::new(String::new(), String::new()));
                if Some(&pane) != app.preview_pane.as_ref() {
                    app.preview_scroll = Scroll::default();
                    app.preview = None;
                    app.preview_error.clear();
                    app.preview_pane = Some(pane);
                }
                match screens.take(key) {
                    Some(Ok(preview)) => {
                        app.preview = Some(preview);
                        app.preview_error.clear();
                    }
                    Some(Err(error)) => {
                        app.preview = None;
                        app.preview_error = error;
                    }
                    None => {}
                }
            } else if let Some(screens) = &app.machine_screens {
                screens.want(None);
            }
            if let Some(pane) = target.filter(|_| machine_key.is_none())
                && (Some(&pane) != app.preview_pane.as_ref()
                    || app.preview_time.elapsed() >= preview_interval)
            {
                // Schedule from capture start so capture/render time doesn't
                // accumulate on top of the frame interval.
                app.preview_time = Instant::now();
                if Some(&pane) != app.preview_pane.as_ref() {
                    app.preview_scroll = Scroll::default();
                }
                match crate::preview::capture(&hosts, &pane) {
                    Ok(preview) => {
                        app.preview = Some(preview);
                        app.preview_error.clear();
                    }
                    Err(error) => {
                        app.preview = None;
                        app.preview_error = error.to_string();
                    }
                }
                app.preview_pane = Some(pane);
            }
            terminal.draw(|f| app.draw(f))?;
            if std::mem::take(&mut app.file_open_changed) {
                save_file_open(&app.file_open);
            }
            if app.interaction.is_some() && app.preview_area.is_empty() {
                app.interaction = None;
                app.error = "Preview is hidden; returned to navigation.".into();
            }
            let wait = if capturing {
                preview_interval
                    .saturating_sub(app.preview_time.elapsed())
                    .min(Duration::from_millis(100))
            } else {
                Duration::from_millis(100)
            };
            let event = match futures_core::Stream::poll_next(
                std::pin::Pin::new(&mut events),
                &mut event_context,
            ) {
                std::task::Poll::Ready(Some(event)) => event?,
                std::task::Poll::Ready(None) => return Ok(None),
                std::task::Poll::Pending => {
                    let _ = wake_receiver.recv_timeout(wait);
                    continue;
                }
            };
            if let Event::Key(key) = &event
                && key.kind != KeyEventKind::Release
                && app.config.keys.action(*key) == Some(Action::FocusMaster)
            {
                initial_project = None;
                app.focus_master();
                continue;
            }
            if let Some(dialog) = &mut app.session_dialog {
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if dialog.key(key, &app.config.keys, &hosts) {
                            if app.config.keys.action(key) == Some(Action::Abort) {
                                return Ok(None);
                            }
                            app.session_dialog = None;
                        }
                    }
                    Event::Paste(text) => dialog.paste(&text),
                    _ => {}
                }
                continue;
            }
            if let Some(dialog) = &mut app.launch_dialog {
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if dialog.key(key, &app.config.keys, &hosts) {
                            app.launch_dialog = None;
                        }
                    }
                    Event::Paste(text) => dialog.paste(&text),
                    _ => {}
                }
                continue;
            }
            if let Some(dialog) = &mut app.team_dialog {
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if dialog.key(key, &app.config.keys, &hosts) {
                            app.team_dialog = None;
                        }
                    }
                    Event::Paste(text) => dialog.paste(&text),
                    _ => {}
                }
                continue;
            }
            if let Some(screen) = &mut app.tasks_screen {
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if app.config.keys.action(key) == Some(Action::Abort) && !screen.busy() {
                            return Ok(None);
                        }
                        if screen.key(key, &app.config.keys, &app.hub) {
                            app.tasks_screen = None;
                        }
                    }
                    Event::Paste(text) => screen.paste(&text),
                    _ => {}
                }
                continue;
            }
            // A close, stop, or rename over the overview takes its keys, as
            // its agent's terminal does while typing into it.
            if let Some(screen) = &mut app.overview
                && app.schedule_manager.is_none()
                && app.interaction.is_none()
                && !matches!(
                    app.mode,
                    Mode::Kill { .. } | Mode::Stop(_) | Mode::Name { .. }
                )
            {
                let outcome = match event {
                    Event::Mouse(mouse) => screen.mouse(mouse),
                    Event::Paste(text) => {
                        screen.paste(&text);
                        crate::overview_ui::Outcome::Stay
                    }
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if app.config.keys.board_action(key) == Some(Action::Abort) {
                            return Ok(None);
                        }
                        app.error.clear();
                        app.notice.clear();
                        app.warning.clear();
                        screen.key(key, &app.config.keys)
                    }
                    _ => crate::overview_ui::Outcome::Stay,
                };
                match outcome {
                    crate::overview_ui::Outcome::Stay => {}
                    crate::overview_ui::Outcome::Close if screen.standalone => return Ok(None),
                    crate::overview_ui::Outcome::Close => app.overview = None,
                    crate::overview_ui::Outcome::Open(entry) => {
                        if let Some(target) = app.open_overview(entry, &hosts) {
                            return Ok(Some(target));
                        }
                    }
                    crate::overview_ui::Outcome::Act(action, entry) => {
                        app.overview_action(action, entry, hosts.socket())
                    }
                    crate::overview_ui::Outcome::Type => app.overview_type(),
                }
                continue;
            }
            if let Some(manager) = &mut app.schedule_manager {
                match event {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if app.config.keys.action(key) == Some(Action::Abort) && !manager.busy() {
                            return Ok(None);
                        }
                        if manager.key(key, &app.config.keys, &app.schedules, app.scheduler_running)
                        {
                            app.schedule_manager = None;
                        }
                    }
                    Event::Paste(text) => manager.paste(&text),
                    _ => {}
                }
                continue;
            }
            if let Some(target) = &app.interaction {
                let result = match &event {
                    Event::Key(key) if key.kind == KeyEventKind::Release => continue,
                    Event::Key(key)
                        if matches!(
                            app.config.keys.action(*key),
                            Some(Action::PreviewEnter | Action::PreviewExit)
                        ) =>
                    {
                        app.interaction = None;
                        continue;
                    }
                    Event::Key(key) => match KeyPress::from_event(*key) {
                        Some(key) => hosts.type_into(target, &Typed::Key(key)),
                        None => Ok(()),
                    },
                    Event::Paste(text) => hosts.type_into(target, &Typed::Paste(text.clone())),
                    Event::Mouse(mouse)
                        if app
                            .preview_area
                            .contains(Position::new(mouse.column, mouse.row)) =>
                    {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => app.preview_scroll.shift(-3, 0),
                            MouseEventKind::ScrollDown => app.preview_scroll.shift(3, 0),
                            _ => {}
                        }
                        continue;
                    }
                    _ => continue,
                };
                if let Err(error) = result {
                    app.interaction = None;
                    app.error = error.to_string();
                }
                continue;
            }
            if let Event::Paste(text) = &event {
                if matches!(app.mode, Mode::Search) {
                    app.query.push_str(&crate::dialog::pasted_line(text));
                    app.rebuild();
                } else if let Mode::Rename(name) | Mode::Name { input: name, .. } = &mut app.mode {
                    name.push_str(&crate::dialog::pasted_line(text));
                }
                continue;
            }
            if let Event::Mouse(mouse) = event {
                if matches!(app.mode, Mode::Normal) {
                    let over_preview = app
                        .preview_area
                        .contains(Position::new(mouse.column, mouse.row));
                    match mouse.kind {
                        MouseEventKind::ScrollDown if over_preview => {
                            app.preview_scroll.shift(3, 0)
                        }
                        MouseEventKind::ScrollUp if over_preview => app.preview_scroll.shift(-3, 0),
                        MouseEventKind::ScrollLeft if over_preview => {
                            app.preview_scroll.shift(0, -5)
                        }
                        MouseEventKind::ScrollRight if over_preview => {
                            app.preview_scroll.shift(0, 5)
                        }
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
                                continue;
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
                            app.select_position(
                                app.history_offset + (mouse.row - app.history_area.y) as usize,
                            );
                        }
                        MouseEventKind::Down(event::MouseButton::Left)
                            if app
                                .projects_area
                                .contains(Position::new(mouse.column, mouse.row)) =>
                        {
                            app.focus = Focus::Tree;
                            let rows = app.project_rows();
                            let position =
                                app.projects_offset + (mouse.row - app.projects_area.y) as usize;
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
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            let action = app.config.keys.action(key);
            app.error.clear();
            app.notice.clear();
            app.warning.clear();
            if action == Some(Action::Abort) {
                return Ok(None);
            }
            if matches!(app.mode, Mode::Normal | Mode::Search) {
                let direction = match action {
                    Some(Action::PreviousProject) => Some(-1),
                    Some(Action::NextProject) => Some(1),
                    _ => None,
                };
                if let Some(direction) = direction {
                    // Printable search input remains text, including rebound letters.
                    if !matches!(app.mode, Mode::Search)
                        || !matches!(key.code, KeyCode::Char(_))
                        || key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    {
                        app.move_project(direction);
                        continue;
                    }
                }
            }
            match &mut app.mode {
                Mode::Search => {
                    match action {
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
                            if !matches!(key.code, KeyCode::Char(_))
                                || key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            app.move_by(1)
                        }
                        Some(Action::Up)
                            if !matches!(key.code, KeyCode::Char(_))
                                || key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            app.move_by(-1)
                        }
                        _ => {
                            if let KeyCode::Char(c) = key.code
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            {
                                app.query.push(c);
                                app.rebuild();
                                app.select_search_match();
                            }
                        }
                    }
                    app.rebuild();
                    continue;
                }
                Mode::Help => {
                    match action {
                        Some(Action::Down) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(1).min(app.help_max_scroll)
                        }
                        Some(Action::Up) => app.help_scroll = app.help_scroll.saturating_sub(1),
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll)
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        Some(Action::First) => app.help_scroll = 0,
                        Some(Action::Last) => app.help_scroll = app.help_max_scroll,
                        _ => {}
                    }
                    if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                        app.mode = Mode::Normal;
                    }
                    continue;
                }
                Mode::Jump { input, hints } => {
                    match action {
                        Some(Action::Cancel) => app.mode = Mode::Normal,
                        Some(Action::Backspace) => {
                            input.pop();
                        }
                        _ if matches!(key.code, KeyCode::Char(c) if c.is_ascii_alphanumeric())
                            && !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                        {
                            let KeyCode::Char(c) = key.code else {
                                unreachable!()
                            };
                            input.push(c);
                            if let Some(i) = hints.labels.iter().position(|label| label == input) {
                                if app.activate_hint(i)
                                    && let Some(target) = app.open_selected(&hosts)
                                {
                                    return Ok(Some(target));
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
                    continue;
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
                                // A host refuses a name in use; say so, keeping the name to edit.
                                let taken =
                                    hosts.sessions_of(&target.server).ok().and_then(|sessions| {
                                        sessions
                                            .into_iter()
                                            .find(|session| session.name == *input)
                                            .map(|session| session.id)
                                    });
                                if row.kind == Kind::Session
                                    && taken.is_some_and(|id| id != target.target)
                                {
                                    app.error = format!(
                                        "A session named {input} already exists; choose another name."
                                    );
                                    continue;
                                }
                                let result = hosts.rename(row.kind.into(), &target, input);
                                if let Err(e) = result {
                                    app.error = e.to_string();
                                }
                            }
                            app.mode = Mode::Normal;
                        }
                        _ => {
                            if let KeyCode::Char(c) = key.code
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            {
                                input.push(c);
                            }
                        }
                    }
                    continue;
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
                            let named = crate::server::shared(hosts.socket()).and_then(|server| {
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
                                && !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                            {
                                input.push(c);
                            }
                        }
                    }
                    continue;
                }
                Mode::Kill {
                    deletion,
                    machine_plan,
                } => {
                    match action {
                        Some(Action::Cancel) => app.mode = Mode::Normal,
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll);
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        Some(Action::Confirm) => {
                            // The worker rebuilds the plan from its own state and
                            // carries it out only if it is what was confirmed.
                            let deletion = deletion.clone();
                            match deletion_request(&deletion, machine_plan.as_ref()).and_then(
                                |(method, arguments)| {
                                    crate::server::shared(hosts.socket())?.call(method, arguments)
                                },
                            ) {
                                Ok(_) => {
                                    for (entry, _) in &deletion.entries {
                                        app.remove_history(entry);
                                    }
                                    app.notice = deletion_done(&deletion);
                                }
                                Err(error) => app.error = format!("{error:#}"),
                            }
                            app.tags.clear();
                            app.mode = Mode::Normal;
                        }
                        _ => {}
                    }
                    continue;
                }
                Mode::Stop(targets) => {
                    match action {
                        Some(Action::Cancel) => app.mode = Mode::Normal,
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll);
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        Some(Action::Confirm) => {
                            let targets = std::mem::take(targets);
                            app.notice = format!(
                                "Stopping {} agent{}…",
                                targets.len(),
                                if targets.len() == 1 { "" } else { "s" }
                            );
                            app.stopping = Some(stop_agents(&hosts, targets));
                            app.tags.clear();
                            app.mode = Mode::Normal;
                        }
                        _ => {}
                    }
                    continue;
                }
                Mode::FileInfo(folder) => {
                    let folder = folder.clone();
                    match action {
                        Some(Action::Cancel | Action::Confirm | Action::Quit) => {
                            app.mode = Mode::Normal
                        }
                        Some(Action::Trust) => app.decide_file(&folder),
                        Some(Action::Down) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(1).min(app.help_max_scroll);
                        }
                        Some(Action::Up) => app.help_scroll = app.help_scroll.saturating_sub(1),
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll);
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        _ => {}
                    }
                    continue;
                }
                Mode::ProjectFile(_) => {
                    match action {
                        Some(Action::Cancel) => app.mode = Mode::Normal,
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll);
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        Some(Action::Confirm) => {
                            if let Mode::ProjectFile(confirm) = std::mem::take(&mut app.mode) {
                                // Sent once with the hash shown; never retried.
                                match crate::server::shared(hosts.socket())
                                    .map_err(|error| format!("{error:#}"))
                                    .and_then(|server| {
                                        crate::project_file_ui::send(&server, &confirm)
                                    }) {
                                    Ok(notice) => app.notice = notice,
                                    Err(error) => app.error = error,
                                }
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                Mode::Absorb { .. } | Mode::Release(_) => {
                    match action {
                        Some(Action::Cancel) => app.mode = Mode::Normal,
                        Some(Action::PageDown) => {
                            app.help_scroll =
                                app.help_scroll.saturating_add(10).min(app.help_max_scroll);
                        }
                        Some(Action::PageUp) => {
                            app.help_scroll = app.help_scroll.saturating_sub(10)
                        }
                        Some(Action::Confirm) => {
                            // One call each; an unknown outcome is never retried.
                            match std::mem::take(&mut app.mode) {
                                Mode::Absorb { manager, members } => {
                                    app.notice = format!("Making {} their manager…", manager.name);
                                    app.team_change =
                                        Some(assign_team(hosts.socket(), manager, members));
                                }
                                Mode::Release(agents) => {
                                    app.notice = "Releasing…".into();
                                    app.team_change = Some(release_team(hosts.socket(), agents));
                                }
                                _ => {}
                            }
                            app.tags.clear();
                        }
                        _ => {}
                    }
                    continue;
                }
                Mode::Normal => {}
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
                continue;
            }
            // What a share does not allow says why, and sends nothing.
            if let Some(refusal) = action
                .filter(|action| *action != Action::Confirm)
                .and_then(|action| app.share_refusal(action))
            {
                app.error = refusal;
                continue;
            }
            match action {
                Some(Action::Schedule) => app.open_schedules(hosts.socket()),
                Some(Action::Tasks) => app.open_tasks(hosts.socket(), false),
                Some(Action::Calendar) => app.open_tasks(hosts.socket(), true),
                Some(Action::Close)
                    if app.focus == Focus::History || app.selected_entry().is_some() =>
                {
                    if let Some(entry) = app.selected_entry().cloned() {
                        if !entry.exited {
                            app.error = "Select an exited history entry first.".into();
                        } else if app.machine(entry.pid).is_some() {
                            app.delete_machine_conversation(&entry, hosts.socket());
                        } else {
                            match Deletion::new(&app.server, Vec::new(), &app.panes, vec![entry]) {
                                Ok(deletion) => {
                                    app.help_scroll = 0;
                                    app.mode = Mode::Kill {
                                        deletion,
                                        machine_plan: None,
                                    };
                                }
                                Err(error) => app.error = error.to_string(),
                            }
                        }
                    }
                }
                Some(Action::PreviewEnter) => {
                    if let Some(pane) = app.selected_pane().cloned() {
                        match crate::preview::capture(&hosts, &pane.location()).and_then(
                            |preview| crate::host::pinned(&pane).map(|target| (target, preview)),
                        ) {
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
                    } else if app.selected_machine().is_some() {
                        app.error = machine_typing(&app.config.keys);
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
                Some(Action::Quit) => return Ok(None),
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
                    if let Some(row) = app.rows.get(app.selected) {
                        app.branch(!app.is_expanded(&row.key));
                    }
                }
                Some(Action::ExpandAll) => app.all_branches(true),
                Some(Action::CollapseAll) => app.all_branches(false),
                Some(Action::Search) => app.begin_search(),
                Some(Action::Jump) => app.begin_jump(String::new()),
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
                        Sort::Activity => Sort::Name,
                        Sort::Name => Sort::Status,
                        Sort::Status => Sort::Activity,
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
                                if crate::machines_ui::host_cwd(&cwd).is_ok() {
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
                Some(Action::NewAgent) => {
                    // Tagged agents get a new manager; it starts where the first one runs.
                    let team = app.tagged_team_agents();
                    let in_terminal = launch_host.is_none() && crate::terminal::configured();
                    if !team.is_empty() && in_terminal {
                        app.error = "A manager starts in its project's Agents tab, and this chooser starts agents in a new terminal window; open the chooser in tmux to start one.".into();
                        continue;
                    }
                    if let Some(refusal) = app.team_refusal(&team) {
                        app.error = refusal;
                        continue;
                    }
                    let (project, cwd) = match team.first() {
                        Some(first) => (first.project.clone(), first.cwd.clone()),
                        None => match app.launch_place() {
                            Some(place) => place,
                            None => (
                                String::new(),
                                std::env::current_dir()?.to_string_lossy().into_owned(),
                            ),
                        },
                    };
                    let provider = crate::harnesses::default_provider();
                    // A collaborator's agent in a shared project starts in its sharer's machine.
                    if team.is_empty()
                        && let Some((machine, _)) = app.selected_received()
                        && let Some(shared) = &machine.shared
                    {
                        let mut dialog =
                            crate::launch_ui::Dialog::new(String::new(), String::new(), Vec::new())
                                .in_shared(crate::launch_ui::SharedProject {
                                    person: shared.person.clone(),
                                    project: machine.sharer_project.clone(),
                                    by: shared.by.clone(),
                                });
                        dialog.seed_provider(provider);
                        app.launch_dialog = Some(dialog);
                        continue;
                    }
                    let mut dialog = crate::launch_ui::Dialog::new(
                        project,
                        cwd,
                        app.config.master.sessions.profiles.clone(),
                    )
                    .on_server(app.server.clone());
                    // Started from a plain terminal, new agents open beside it.
                    match &launch_host {
                        Some(host) => dialog = dialog.in_host(host.clone()),
                        None if in_terminal => dialog = dialog.in_terminal(),
                        None => {}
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
                    dialog.seed_provider(provider);
                    app.launch_dialog = Some(dialog);
                }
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
                Some(Action::Absorb) => app.absorb_mode(),
                Some(Action::Mute) => app.toggle_mute(hosts.socket(), true),
                Some(Action::Keep) => app.toggle_keep(hosts.socket(), true),
                Some(Action::Release) => app.release_mode(),
                Some(Action::TeamChoice) => app.team_choice_dialog(&hosts),
                Some(Action::Trust) if app.focus == Focus::Tree => app.project_file_mode(),
                Some(Action::Rename) => {
                    if let Some(refusal) = app.named_in_file() {
                        app.error = refusal;
                    } else if let Some((key, input)) = app.name_subject() {
                        app.mode = Mode::Name { key, input };
                    } else if let Some((_, current)) = app.rename_subject() {
                        app.mode = Mode::Rename(current);
                    } else {
                        app.error = "Cannot rename a managed project or a shared window; select an exact pane.".into();
                    }
                }
                Some(Action::Native) => {
                    native = true;
                    return Ok(None);
                }
                Some(Action::Overview) => {
                    app.overview = Some(crate::overview_ui::Screen::new(
                        hosts.clone(),
                        false,
                        app.wake.clone(),
                    ));
                }
                Some(Action::Confirm) => {
                    if let Some(target) = app.open_selected(&hosts) {
                        return Ok(Some(target));
                    }
                }
                None if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if let KeyCode::Char(c) = key.code {
                        let input = c.to_string();
                        let hints = app.jump_hints();
                        if let Some(index) = hints.labels.iter().position(|label| label == &input) {
                            if app.activate_hint(index)
                                && let Some(target) = app.open_selected(&hosts)
                            {
                                return Ok(Some(target));
                            }
                        } else if hints.labels.iter().any(|label| label.starts_with(c)) {
                            app.begin_jump(input);
                        }
                    }
                }
                _ => {}
            }
        }
    })();
    let _ = execute!(
        std::io::stdout(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        crossterm::style::Print("\x1b[>4;0m")
    );
    app.large_icons = [None, None];
    ratatui::restore();
    drop(chooser);
    if let Some(target) = result? {
        hosts.show(client.as_deref(), &target)?;
    } else if native {
        hosts.native_chooser(client.as_deref())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The tree layout: every project's agents in one list.
    fn tree() -> Config {
        Config {
            layout: crate::chooser_layout::Layout::tree(),
            ..Config::default()
        }
    }

    fn hint(index: usize, count: usize) -> String {
        crate::keys::Keys::default().hint(index, count)
    }
    use super::*;

    /// A manager in a tab beside a shell, a member in another tab of its
    /// project, and a member in another project.
    fn team_fixture() -> App {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::icons::Icons::Text,
            ..tree()
        });
        app.icons = IconSet::detect(crate::icons::Icons::Text);
        let agent = |pid: u32, title: &str| crate::codex::Agent {
            provider: Provider::Omp,
            title: title.into(),
            pid,
            session_id: format!("s-{pid}"),
            state: State::Idle,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: String::new(),
            cwd: "/tmp/project".into(),
        };
        let mut fixture = panes();
        let mut other = fixture[2].clone();
        other.session = "$2".into();
        other.session_name = "other".into();
        other.window = "@5".into();
        other.id = "%9".into();
        other.pid = 300;
        other.window_index = 0;
        other.window_active = true;
        other.active = true;
        fixture.push(other);
        fixture[0].agents.push(agent(200, "Lead"));
        fixture[2].agents.push(agent(201, "Fix A"));
        fixture[3].agents.push(agent(202, "Fix B"));
        app.panes = fixture;
        let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
            serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managed_by": managed_by})
        };
        app.teams = Teams::listed(
            &[
                listed(200, "Lead", true, None),
                listed(201, "Fix A", false, Some("k-200")),
                listed(202, "Fix B", false, Some("k-200")),
            ],
            &[],
        );
        app.rebuild();
        app
    }

    fn row_of(app: &App, label: &str) -> usize {
        app.rows
            .iter()
            .position(|row| row.label.contains(label))
            .unwrap_or_else(|| panic!("no row {label}"))
    }

    #[test]
    fn members_nest_beneath_their_manager_and_leave_their_own_place() {
        let mut app = team_fixture();
        let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        // The folded tab shows only the manager besides a shell, so it is the
        // manager's row; members follow it in the tree's order, the other
        // project's named. That project keeps its header.
        assert_eq!(
            labels,
            ["other", "project", "0: Lead *", "other / Fix B", "Fix A"]
        );
        let tab = app.rows[2].key.clone();
        for member in [3, 4] {
            assert_eq!(app.rows[member].parent.as_ref(), Some(&tab));
            assert_eq!(app.rows[member].kind, Kind::Pane);
        }
        // Each member's own tab is gone, and opening its row opens its pane.
        assert!(!labels.iter().any(|label| label.starts_with("1:")));
        for (row, pane) in [(4, 2), (3, 3)] {
            app.selected = row;
            assert_eq!(app.selected_target(), Some(app.panes[pane].location()));
            assert_eq!(
                app.selected_pane().map(|pane| pane.id.as_str()),
                Some(app.panes[pane].id.as_str())
            );
        }
        // Project headers still show each agent running in them.
        assert_eq!(app.rows[1].members.len(), 3);
        assert!(app.rows[0].members.contains(&3));
        // One level deeper than the manager's row, with its mark.
        let screen = rendered(&mut app, 120, 30);
        let line = |text: &str| {
            screen
                .lines()
                .find(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
                .to_owned()
        };
        let indent = |line: String| {
            line.chars()
                .position(|c| matches!(c, '▸' | '└' | '▾'))
                .unwrap()
        };
        // The preview's header names the selected member's manager; the tree does not.
        assert_eq!(indent(line("Fix A")), indent(line("[Manager] Lead")) + 2);
        assert!(!line("Fix A").contains("[Manager]"));
        // Beneath their manager, members carry no member tag.
        assert!(!line("Fix A").contains('↳'), "{}", line("Fix A"));
        assert!(
            !line("other / Fix B").contains('↳'),
            "{}",
            line("other / Fix B")
        );
        // Compact, one column a level.
        let compact = rendered(&mut app, 60, 20);
        let compact_line = |text: &str| {
            compact
                .lines()
                .find(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text} not drawn compact:\n{compact}"))
                .to_owned()
        };
        assert_eq!(
            indent(compact_line("other / Fix B")),
            indent(compact_line("Lead")) + 1
        );
        // Unfolded, the manager's pane is its row; its members go beneath it.
        app.expanded.insert(tab.clone(), true);
        app.rebuild();
        let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "other",
                "project",
                "0: tab 0 *",
                "Lead *",
                "other / Fix B",
                "Fix A",
                "1 %1  fish"
            ]
        );
        assert_eq!(app.rows[5].parent, Some(app.rows[3].key.clone()));
        let screen = rendered(&mut app, 120, 30);
        let line = |text: &str| {
            screen
                .lines()
                .find(|line| line.contains(text))
                .unwrap()
                .to_owned()
        };
        assert_eq!(indent(line("Fix A")), indent(line("[Manager] Lead")) + 2);
        // Released, members are back in their own tabs.
        app.teams.managed_by.clear();
        app.teams.managers.clear();
        app.rebuild();
        let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "other",
                "0: Fix B *",
                "project",
                "0: tab 0 *",
                "Lead *",
                "1 %1  fish",
                "1: Fix A"
            ]
        );
    }

    /// The team fixture with Fix A managing Deep, in another tab of the
    /// other project: three levels.
    fn nested_fixture() -> App {
        let mut app = team_fixture();
        let mut deep = app.panes[3].clone();
        deep.window = "@6".into();
        deep.id = "%10".into();
        deep.pid = 301;
        deep.window_index = 1;
        deep.window_active = false;
        deep.agents[0].pid = 204;
        deep.agents[0].title = "Deep".into();
        app.panes.push(deep);
        let listed = |pid: u32, title: &str, manager: bool, managed_by: Option<&str>| {
            serde_json::json!({"provider": "omp", "pid": pid, "title": title,
                "conversation_key": format!("k-{pid}"), "manager": manager,
                "managed_by": managed_by})
        };
        app.teams = Teams::listed(
            &[
                listed(200, "Lead", true, None),
                listed(201, "Fix A", true, Some("k-200")),
                listed(202, "Fix B", false, Some("k-200")),
                listed(204, "Deep", false, Some("k-201")),
            ],
            &[],
        );
        app.rebuild();
        app
    }

    #[test]
    fn teams_nest_three_levels_beneath_their_managers() {
        let mut app = nested_fixture();
        let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            shown,
            [
                "other",
                "project",
                "0: Lead *",
                "other / Fix B",
                "Fix A",
                "other / Deep"
            ]
        );
        let fix_a = row_of(&app, "Fix A");
        let deep = row_of(&app, "Deep");
        assert_eq!(app.rows[deep].parent, Some(app.rows[fix_a].key.clone()));
        app.selected = deep;
        assert_eq!(app.selected_target(), Some(app.panes[4].location()));
        // The preview names the selected agent; select one no row matches.
        app.selected = row_of(&app, "Fix B");
        let screen = rendered(&mut app, 120, 30);
        let line = |text: &str| {
            screen
                .lines()
                .find(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
                .to_owned()
        };
        let indent = |line: String| {
            line.chars()
                .position(|c| matches!(c, '▸' | '└' | '▾' | '├'))
                .unwrap_or_else(|| panic!("no branch in {line}"))
        };
        assert_eq!(indent(line("Fix A")), indent(line("[Manager] Lead")) + 2);
        assert_eq!(indent(line("Deep")), indent(line("Fix A")) + 2);
        assert!(line("Fix A").contains("[Manager]"), "{}", line("Fix A"));
        assert!(!line("Deep").contains('↳'), "{}", line("Deep"));
        // The projects view lists the whole tree in the top manager's project.
        app.config.layout = crate::chooser_layout::Layout::default();
        app.rebuild();
        app.selected = row_of(&app, "project");
        assert_eq!(
            labels(&app, app.agent_rows()),
            ["0: Lead *", "other / Fix B", "Fix A", "other / Deep"]
        );
        // A sub-manager released leaves its manager and keeps its team.
        app.config.layout = crate::chooser_layout::Layout::tree();
        app.rebuild();
        app.selected = row_of(&app, "Fix A");
        app.release_mode();
        let screen = rendered(&mut app, 120, 30);
        assert!(
            screen.contains("Release 1 agent from its manager?"),
            "{screen}"
        );
        assert!(
            screen.contains("leaves Lead's team and keeps its own"),
            "{screen}"
        );
        app.mode = Mode::Normal;
        app.teams.managed_by.remove("k-201");
        app.rebuild();
        let shown: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            shown,
            [
                "other",
                "project",
                "0: Lead *",
                "other / Fix B",
                "1: Fix A",
                "other / Deep"
            ]
        );
        assert_eq!(
            app.rows[row_of(&app, "Deep")].parent,
            Some(app.rows[row_of(&app, "1: Fix A")].key.clone())
        );
    }

    #[test]
    fn a_team_that_loops_nests_nowhere() {
        let listed = |pid: u32, managed_by: &str| {
            serde_json::json!({"provider": "omp", "pid": pid, "title": "A",
                "conversation_key": format!("k-{pid}"), "manager": true,
                "managed_by": managed_by})
        };
        let teams = Teams::listed(&[listed(1, "k-2"), listed(2, "k-1")], &[]);
        assert!(teams.managed_by.is_empty());
        let mut app = nested_fixture();
        app.teams.managed_by.insert("k-200".into(), "k-204".into());
        let looping = Teams::listed(
            &app.teams
                .managed_by
                .iter()
                .map(|(key, manager)| {
                    serde_json::json!({"conversation_key": key,
                    "manager": true, "managed_by": manager})
                })
                .collect::<Vec<_>>(),
            &[],
        );
        assert!(!looping.managed_by.contains_key("k-200"));
        assert!(!looping.under("k-204", "k-200"));
    }

    #[test]
    fn the_projects_view_lists_members_beneath_their_manager_in_its_project() {
        let mut app = team_fixture();
        app.config.layout = crate::chooser_layout::Layout::default();
        app.rebuild();
        assert_eq!(labels(&app, app.project_rows()), ["other", "project"]);
        app.selected = 1;
        assert_eq!(
            labels(&app, app.agent_rows()),
            ["0: Lead *", "other / Fix B", "Fix A"]
        );
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("other / Fix B"), "{screen}");
        // Their own project says where they went.
        app.selected = 0;
        assert!(app.agent_rows().is_empty());
        let screen = rendered(&mut app, 200, 50);
        assert!(
            screen.contains("Its agents are listed beneath their manager's."),
            "{screen}"
        );
    }

    #[test]
    fn a_member_away_from_its_manager_names_it_and_the_name_gives_way_first() {
        let mut app = team_fixture();
        // The manager's project folded, its members stay in their own tabs,
        // each naming its manager; Fix A's project is folded with it.
        let project = app.rows[row_of(&app, "project")].key.clone();
        app.expanded.insert(project, false);
        app.rebuild();
        let screen = rendered(&mut app, 120, 30);
        let line = |screen: &str, text: &str| {
            screen
                .lines()
                .find(|line| line.contains(text))
                .unwrap_or_else(|| panic!("{text} not drawn:\n{screen}"))
                .to_owned()
        };
        assert!(line(&screen, "Fix B").contains("Fix B ↳ Lead"), "{screen}");
        // Narrow, the name shortens and the tag stays whole.
        app.teams
            .names
            .insert("k-200".into(), "Lead the release".into());
        app.teams
            .names
            .insert("k-202".into(), "Fix the flaky parser test".into());
        for pane in &mut app.panes {
            for agent in &mut pane.agents {
                if agent.pid == 202 {
                    agent.title = "Fix the flaky parser test".into();
                }
            }
        }
        app.rebuild();
        let narrow = rendered(&mut app, 40, 20);
        let row = line(&narrow, "↳");
        assert!(row.contains("↳ Lead the release"), "{narrow}");
        assert!(row.contains("Fix t…"), "{narrow}");
        assert!(!row.contains("Fix the flaky parser test"), "{narrow}");
        // A manager the chooser does not list gives no tag.
        app.teams.names.remove("k-200");
        let screen = rendered(&mut app, 120, 30);
        assert!(!screen.contains('↳'), "{screen}");
    }

    #[test]
    fn history_tags_managers_and_names_every_members_manager() {
        let mut app = team_fixture();
        let lead = app.panes[0].clone();
        let member = app.panes[2].clone();
        let mut entries = [
            activity(&lead, State::Idle, 2),
            activity(&member, State::Running, 1),
        ];
        entries[0].pid = 200;
        entries[0].title = "Lead".into();
        entries[1].pid = 201;
        entries[1].title = "Fix A".into();
        for entry in &mut entries {
            entry.provider = "omp".into();
            entry.session_id = format!("s-{}", entry.pid);
        }
        let (lead_key, member_key) = (
            crate::lifecycle::conversation(&entries[0]),
            crate::lifecycle::conversation(&entries[1]),
        );
        app.teams.managers.insert(lead_key.clone());
        app.teams.names.insert(lead_key.clone(), "Lead".into());
        app.teams.managed_by.insert(member_key, lead_key);
        app.history = entries.to_vec();
        app.rebuild_history();
        let screen = rendered(&mut app, 160, 30);
        let history: Vec<&str> = screen
            .lines()
            .filter(|line| line.contains("project / "))
            .collect();
        assert!(
            history.iter().any(|line| line.contains("[Manager] Lead")),
            "{screen}"
        );
        assert!(
            history.iter().any(|line| line.contains("Fix A ↳ Lead")),
            "{screen}"
        );
    }

    #[test]
    fn muted_agents_show_the_glyph_and_the_mute_key_toggles_them() {
        let mut app = team_fixture();
        let glyph = app.icons.get(Icon::Muted);
        // Nothing muted: the key mutes the selection; tagged, the tagged agents.
        app.selected = row_of(&app, "Fix A");
        assert_eq!(app.mute_targets(true), Ok((vec!["k-201".to_owned()], true)));
        app.tags.insert(app.rows[row_of(&app, "Lead")].key.clone());
        app.tags.insert(app.rows[row_of(&app, "Fix B")].key.clone());
        assert_eq!(
            app.mute_targets(true),
            Ok((vec!["k-200".to_owned(), "k-202".to_owned()], true))
        );
        // The board's key takes its window's agent alone.
        assert_eq!(
            app.mute_targets(false),
            Ok((vec!["k-201".to_owned()], true))
        );
        app.tags.clear();
        // Muted, every view marks it beside its status, and the key unmutes.
        app.teams.muted.insert("k-201".into());
        assert_eq!(
            app.mute_targets(true),
            Ok((vec!["k-201".to_owned()], false))
        );
        // The list's column, left of the panels beside it.
        let mark = |screen: &str, title: &str| {
            screen
                .lines()
                .map(|line| line.split("││").next().unwrap_or_default())
                .find(|line| line.contains(title))
                .unwrap_or_else(|| panic!("{title} not drawn:\n{screen}"))
                .contains(glyph)
        };
        let tree = rendered(&mut app, 160, 40);
        assert!(mark(&tree, "Fix A") && !mark(&tree, "Lead"), "{tree}");
        assert_eq!(app.mute_hint(), "unmute");
        app.config.layout = crate::chooser_layout::Layout::default();
        app.rebuild();
        app.selected = row_of(&app, "Fix A");
        let projects = rendered(&mut app, 200, 50);
        assert!(
            mark(&projects, "Fix A") && !mark(&projects, "Lead"),
            "{projects}"
        );
        // History rows too.
        let mut entry = activity(&app.panes[2], State::Idle, 1);
        entry.title = "Fix A".into();
        entry.session_id = "s-201".into();
        app.update_history(vec![entry.clone()]);
        app.teams.muted = HashSet::from([crate::lifecycle::conversation(&entry)]);
        app.focus = Focus::History;
        let history = rendered(&mut app, 200, 50);
        let line = history
            .lines()
            .find(|line| line.contains("Activity history"))
            .map(|_| history.split("Activity history").nth(1).unwrap().to_owned())
            .unwrap();
        assert!(
            line.lines()
                .any(|row| row.contains("Fix A") && row.contains(glyph)),
            "{history}"
        );
        // A row with no mark keeps its age and title in line with a marked one.
        let mut other = activity(&app.panes[0], State::Idle, 2);
        other.title = "Unmarked".into();
        other.session_id = "s-209".into();
        app.update_history(vec![entry.clone(), other]);
        let history = rendered(&mut app, 200, 50);
        let column = |title: &str| {
            history
                .lines()
                .filter_map(|line| line.split("││").nth(1))
                .find_map(|row| row.find(title).map(|at| row[..at].chars().count()))
                .unwrap_or_else(|| panic!("{title} not in history:\n{history}"))
        };
        assert_eq!(column("Fix A"), column("Unmarked"), "{history}");
        // Nothing to mute on a project's header.
        app.focus = Focus::Tree;
        app.selected = 0;
        assert!(app.mute_targets(true).is_err());
    }

    #[test]
    fn kept_conversations_show_the_pin_and_the_keep_key_toggles_them() {
        let mut app = team_fixture();
        let glyph = app.icons.get(Icon::Kept);
        app.selected = row_of(&app, "Fix A");
        assert_eq!(app.keep_targets(true), Ok((vec!["k-201".to_owned()], true)));
        assert_eq!(app.keep_hint(), "keep");
        app.tags.insert(app.rows[row_of(&app, "Lead")].key.clone());
        app.tags.insert(app.rows[row_of(&app, "Fix B")].key.clone());
        assert_eq!(
            app.keep_targets(true),
            Ok((vec!["k-200".to_owned(), "k-202".to_owned()], true))
        );
        assert_eq!(
            app.keep_targets(false),
            Ok((vec!["k-201".to_owned()], true))
        );
        app.tags.clear();
        app.teams.kept.insert("k-201".into());
        assert_eq!(
            app.keep_targets(true),
            Ok((vec!["k-201".to_owned()], false))
        );
        assert_eq!(app.keep_hint(), "unkeep");
        let mark = |screen: &str, title: &str| {
            screen
                .lines()
                .map(|line| line.split("││").next().unwrap_or_default())
                .find(|line| line.contains(title))
                .unwrap_or_else(|| panic!("{title} not drawn:\n{screen}"))
                .contains(glyph)
        };
        let tree = rendered(&mut app, 160, 40);
        assert!(mark(&tree, "Fix A") && !mark(&tree, "Lead"), "{tree}");
        assert!(
            tree.contains("unkeep"),
            "the footer names the key's effect:\n{tree}"
        );
        // An exited conversation shows when auto-delete deletes it, and the bookmark once kept.
        let mut entry = activity(&app.panes[2], State::Idle, 1);
        entry.title = "Gone soon".into();
        entry.session_id = "s-gone".into();
        entry.exited = true;
        app.update_history(vec![entry.clone()]);
        let key = crate::lifecycle::conversation(&entry);
        let now = chrono::Utc::now().timestamp_millis();
        app.teams
            .deletes
            .insert(key.clone(), now + 2 * 86_400_000 + 60_000);
        app.focus = Focus::History;
        let history = rendered(&mut app, 200, 50);
        let row = |screen: &str| {
            screen
                .split("Activity history")
                .nth(1)
                .and_then(|panel| panel.lines().find(|row| row.contains("Gone soon")))
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("no history row:\n{screen}"))
        };
        assert!(row(&history).contains("deletes in 2d"), "{history}");
        assert!(!row(&history).contains(glyph), "{history}");
        app.teams.deletes.clear();
        app.teams.kept.insert(key);
        let history = rendered(&mut app, 200, 50);
        assert!(
            row(&history).contains(glyph) && !row(&history).contains("deletes"),
            "{history}"
        );
        assert_eq!(
            app.keep_targets(false),
            Ok((vec![crate::lifecycle::conversation(&entry)], false))
        );
        app.focus = Focus::Tree;
        app.selected = 0;
        assert!(app.keep_targets(true).is_err());
    }

    #[test]
    fn deletion_times_count_down_rounded_down_as_the_apps_do() {
        // As the apps count down: rounded down.
        let hour = 3_600_000;
        assert_eq!(deletes_in(72 * hour, 0), "deletes in 3d");
        assert_eq!(deletes_in(71 * hour, 0), "deletes in 2d");
        assert_eq!(deletes_in(24 * hour, 0), "deletes in 1d");
        assert_eq!(deletes_in(23 * hour + 54 * 60_000, 0), "deletes in 23h");
        assert_eq!(deletes_in(hour, 0), "deletes in 1h");
        assert_eq!(deletes_in(59 * 60_000, 0), "deletes in 59m");
        assert_eq!(deletes_in(30_000, 0), "deletes soon");
        assert_eq!(deletes_in(0, hour), "deletes soon");
    }

    #[test]
    fn members_stay_in_place_when_their_manager_is_not_shown() {
        // Searched away.
        let mut app = team_fixture();
        app.query = "fix".into();
        app.rebuild();
        assert!(app.rows.iter().any(|row| row.label == "1: Fix A"));
        assert!(app.rows.iter().all(|row| row.label != "Fix A"));
        // Its project folded.
        let mut app = team_fixture();
        app.expanded
            .insert(app.rows[row_of(&app, "project")].key.clone(), false);
        app.rebuild();
        let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(labels, ["other", "0: Fix B *", "project"]);
        // Its folded tab shows another agent that is not its member.
        let mut app = team_fixture();
        let stranger = crate::codex::Agent {
            pid: 203,
            title: "Stranger".into(),
            ..app.panes[0].agents[0].clone()
        };
        app.panes[1].agents.push(stranger);
        app.rebuild();
        assert!(app.rows.iter().any(|row| row.label == "1: Fix A"));
        assert!(app.rows.iter().all(|row| !row.label.contains(" / Fix B")));
    }

    #[test]
    fn team_actions_refuse_what_the_worker_would() {
        let mut app = team_fixture();
        let lead = row_of(&app, "Lead");
        // Nothing tagged.
        app.selected = lead;
        app.absorb_mode();
        assert!(app.error.starts_with("Tag the agents"), "{}", app.error);
        // Teams nest: a member may manage, and a manager may join a team,
        // but never one it leads at any depth.
        let fix_a = app.rows[row_of(&app, "Fix A")].key.clone();
        app.tags.insert(fix_a.clone());
        app.selected = row_of(&app, "Fix B");
        app.absorb_mode();
        assert!(
            matches!(&app.mode, Mode::Absorb { manager, .. } if manager.key == "k-202"),
            "{}",
            app.error
        );
        app.mode = Mode::Normal;
        app.tags.clear();
        app.tags.insert(app.rows[lead].key.clone());
        app.selected = row_of(&app, "Fix A");
        app.absorb_mode();
        assert_eq!(
            app.error,
            "Lead leads Fix A's team, so it cannot join it; untag it."
        );
        app.error.clear();
        app.tags.insert(fix_a.clone());
        app.release_mode();
        assert!(matches!(&app.mode, Mode::Release(agents) if agents.len() == 2));
        app.mode = Mode::Normal;
        assert_eq!(app.team_refusal(&app.tagged_team_agents()), None);
        // The selected manager takes the tagged agents.
        app.tags.clear();
        app.tags.insert(fix_a);
        app.selected = lead;
        app.absorb_mode();
        let Mode::Absorb { manager, members } = &app.mode else {
            panic!("no confirmation: {}", app.error);
        };
        assert_eq!(manager.key, "k-200");
        assert_eq!(
            members.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(),
            ["k-201"]
        );
        let screen = rendered(&mut app, 120, 30);
        assert!(
            screen.contains("Make Lead the manager of 1 tagged agent?"),
            "{screen}"
        );
        assert!(screen.contains("already its member"), "{screen}");
        // Releasing a manager dissolves its team.
        app.mode = Mode::Normal;
        app.tags.clear();
        app.release_mode();
        let screen = rendered(&mut app, 120, 30);
        assert!(screen.contains("Dissolve 1 team?"), "{screen}");
        assert!(
            screen.contains("its 2 members go on without it"),
            "{screen}"
        );
        // The Master never manages.
        app.mode = Mode::Normal;
        app.config.master.project = "other".into();
        app.teams.managers.clear();
        app.teams.managed_by.clear();
        app.rebuild();
        app.tags.insert(app.rows[row_of(&app, "Fix A")].key.clone());
        app.selected = row_of(&app, "Fix B");
        app.absorb_mode();
        assert!(
            app.error.contains("The Master leads every agent"),
            "{}",
            app.error
        );
    }

    #[test]
    fn the_team_choice_key_opens_on_a_manager_only() {
        let mut app = team_fixture();
        app.selected = row_of(&app, "Fix A");
        let refusal = app.team_choice_manager().unwrap_err();
        assert_eq!(
            refusal,
            "E sets a manager's team model and effort; select a manager."
        );
        let offered = |screen: String| {
            screen
                .replace('\u{a0}', " ")
                .contains("E team model & effort")
        };
        assert!(!offered(rendered(&mut app, 220, 40)));
        app.selected = row_of(&app, "Lead");
        let manager = app.team_choice_manager().unwrap();
        assert_eq!(
            (manager.key.as_str(), manager.name.as_str()),
            ("k-200", "Lead")
        );
        // The footer offers it on a manager.
        assert!(offered(rendered(&mut app, 220, 40)));
        app.team_dialog = Some(crate::launch_ui::TeamDialog::new(manager.key, manager.name));
        let screen = rendered(&mut app, 120, 30);
        assert!(screen.contains("Team model & effort"), "{screen}");
        assert!(screen.contains("Manager"), "{screen}");
        assert!(screen.contains("Lead"), "{screen}");
        // With no save under way, the Master key closes it.
        app.focus_master();
        assert!(app.team_dialog.is_none());
    }

    #[test]
    fn renaming_a_row_with_one_agent_names_its_conversation() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        let agent = |pid: u32, session: &str, title: &str| crate::codex::Agent {
            provider: Provider::Claude,
            title: title.into(),
            pid,
            session_id: session.into(),
            state: crate::codex::State::Idle,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: String::new(),
            cwd: "/tmp/project".into(),
        };
        let mut fixture = panes();
        fixture[0].agents.push(agent(200, "s-0", "Fix it"));
        fixture[2].agents.push(agent(201, "s-1", "One"));
        fixture[2].agents.push(agent(202, "s-2", "Two"));
        app.panes = fixture;
        app.rebuild();
        let row = |app: &App, kind: Kind, pane: usize| {
            app.rows
                .iter()
                .position(|row| row.kind == kind && row.members.contains(&pane))
                .unwrap()
        };
        app.selected = row(&app, Kind::Pane, 0);
        assert_eq!(
            app.name_subject(),
            Some((
                crate::names::key(Provider::Claude, 200, "s-0"),
                "Fix it".into()
            ))
        );
        // A tab with two agents, a pane without one, and a session rename
        // in tmux as before.
        for (kind, pane) in [(Kind::Window, 2), (Kind::Pane, 1), (Kind::Session, 0)] {
            app.selected = row(&app, kind, pane);
            assert_eq!(app.name_subject(), None);
            assert!(app.rename_subject().is_some());
        }
    }

    #[test]
    fn searching_selects_the_row_named_like_the_query() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.selected = 0;
        app.query = "tab 1".into();
        app.rebuild();
        app.select_search_match();
        assert!(
            app.rows[app.selected].label.contains("tab 1"),
            "{}",
            app.rows[app.selected].label
        );
        // A query that matches only what rows hold, not their names, keeps
        // the selection the rebuild left.
        app.query = "terminal".into();
        app.rebuild();
        let kept = app.selected;
        app.select_search_match();
        assert_eq!(app.selected, kept);
    }

    #[test]
    fn private_numeric_ids_do_not_merge_or_expand_deletion_scope() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        let public = panes().remove(0);
        let mut private = public.clone();
        private.server = "private,2".into();
        private.managed_project = Some(public.project().to_owned());
        app.panes = vec![public, private];
        app.rebuild();
        assert_eq!(
            app.rows
                .iter()
                .filter(|row| row.kind == Kind::Window)
                .count(),
            2
        );
        assert_eq!(
            app.rows
                .iter()
                .map(|row| &row.key)
                .collect::<HashSet<_>>()
                .len(),
            app.rows.len()
        );
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Pane && row.pane == Some(1))
            .unwrap();
        assert_eq!(app.selected_target(), Some(app.panes[1].location()));
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing exact confirmation")
        };
        assert!(deletion.validate_members(&app.panes).is_ok());
        assert!(Deletion::contains(&deletion.targets, &app.panes[1]));
        assert!(!Deletion::contains(&deletion.targets, &app.panes[0]));
        let mut changed = app.panes.clone();
        changed[1].server = "private,3".into();
        assert!(deletion.validate_members(&changed).is_err());
    }

    #[test]
    fn deletion_scope_enumerates_all_descendants_without_prefix_matches() {
        let mut all = panes();
        let mut unrelated = all[0].clone();
        unrelated.session = "$10".into();
        unrelated.window = "@10".into();
        unrelated.id = "%10".into();
        all.push(unrelated);
        let session = vec![(
            Kind::Session,
            TerminalRef::new("test,1".into(), "$1".into()),
        )];
        assert_eq!(
            all.iter()
                .filter(|pane| Deletion::contains(&session, pane))
                .map(|pane| pane.id.as_str())
                .collect::<Vec<_>>(),
            vec!["%0", "%1", "%2"]
        );
        let window = vec![(
            Kind::Window,
            TerminalRef::new("test,1".into(), "$1:@0".into()),
        )];
        assert_eq!(
            all.iter()
                .filter(|pane| Deletion::contains(&window, pane))
                .map(|pane| pane.id.as_str())
                .collect::<Vec<_>>(),
            vec!["%0", "%1"]
        );
        let tagged = vec![
            (
                Kind::Pane,
                TerminalRef::new("test,1".into(), "$1:@0.%1".into()),
            ),
            (
                Kind::Pane,
                TerminalRef::new("test,1".into(), "$1:@1.%2".into()),
            ),
        ];
        assert_eq!(
            all.iter()
                .filter(|pane| Deletion::contains(&tagged, pane))
                .map(|pane| pane.id.as_str())
                .collect::<Vec<_>>(),
            vec!["%1", "%2"]
        );
    }
    use crate::host::tests::panes;

    #[test]
    fn master_first_in_every_sort_preserves_navigation() {
        for sort in [Sort::Name, Sort::Activity, Sort::Status] {
            for reverse in [false, true] {
                let mut app = App::new(Config {
                    view: View::All,
                    expand: Expand::Sessions,
                    sort,
                    ..tree()
                });
                app.panes = tracked_panes();
                for (i, name) in ["alpha", "beta", "z-master"].into_iter().enumerate() {
                    app.panes[i].session = format!("${i}");
                    app.panes[i].session_name = name.into();
                    app.panes[i].activity = i as u64;
                }
                app.panes[0].agents[0].state = State::Running;
                app.panes[1].agents[0].state = State::Input;
                app.reverse = reverse;
                app.config.master.project = "absent".into();
                app.rebuild();
                let ordinary: Vec<_> = app
                    .rows
                    .iter()
                    .filter(|row| row.label != "z-master")
                    .map(|row| row.label.clone())
                    .collect();
                app.selected = app.rows.iter().position(|row| row.label == "beta").unwrap();
                app.config.master.project = "z-master".into();
                app.rebuild();
                assert_eq!(app.rows[0].label, "z-master");
                assert_eq!(app.rows[app.selected].label, "beta");
                assert_eq!(
                    app.rows[1..]
                        .iter()
                        .map(|row| row.label.clone())
                        .collect::<Vec<_>>(),
                    ordinary
                );
                app.focus_master();
                // The Master project's agent row, not its header.
                let master = &app.rows[app.selected];
                assert!(master.kind != Kind::Session && master.members == [2]);
                app.move_project(1);
                let navigated = app.rows[app.selected].key.clone();
                app.rebuild();
                assert_eq!(app.rows[app.selected].key, navigated);
            }
        }
    }

    #[test]
    fn escape_shows_every_project_even_one_with_no_agent() {
        let mut app = App::new(tree());
        app.panes = panes();
        app.query = "x".into();
        app.attention_only = true;
        app.agent_filter = View::Codex;
        app.clear_filters();
        assert!(app.query.is_empty() && !app.attention_only);
        assert!(app.agent_filter == View::All);
        // The fixture's project has no agent, so only All lists it.
        assert!(app.rows.iter().any(|row| row.label == "project"));
        app.agent_filter = tree().view;
        app.rebuild();
        assert!(!app.rows.iter().any(|row| row.label == "project"));
        app.clear_filters();
        assert!(app.rows.iter().any(|row| row.label == "project"));
    }

    #[test]
    fn focus_master_cancels_modes_clears_filters_and_reports_absence() {
        let mut app = App::new(tree());
        app.panes = panes();
        app.config.master.project = "project".into();
        for mode in [
            Mode::Normal,
            Mode::Search,
            Mode::Rename("unsubmitted".into()),
            Mode::Help,
        ] {
            app.mode = mode;
            app.focus = Focus::History;
            app.query = "no match".into();
            app.attention_only = true;
            app.agent_filter = View::Codex;
            app.focus_master();
            assert!(matches!(app.mode, Mode::Normal));
            assert!(app.focus == Focus::Tree);
            assert_eq!(app.rows[app.selected].label, "project");
            assert!(app.query.is_empty());
            assert!(app.agent_filter == View::All);
            assert!(!app.attention_only);
        }
        app.begin_jump("a".into());
        app.focus_master();
        assert!(matches!(app.mode, Mode::Normal));
        app.config.master.project = "missing-master".into();
        let selected = app.rows[app.selected].key.clone();
        app.focus_master();
        assert!(app.error.contains("missing-master"));
        assert_eq!(app.rows[app.selected].key, selected);
        assert!(!app.rows.iter().any(|row| row.label == "missing-master"));
    }

    #[test]
    fn agents_are_found_by_the_state_the_legend_names() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        for (pane, state) in [(1, State::Unknown), (2, State::Input)] {
            app.panes[pane].agents.push(crate::codex::Agent {
                question_pending: false,
                provider: Provider::Claude,
                title: format!("agent {pane}"),
                pid: 40 + pane as u32,
                session_id: format!("s{pane}"),
                state,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
            });
        }
        for (query, found, hidden) in [
            ("unknown", "agent 1", "agent 2"),
            ("waiting", "agent 2", "agent 1"),
        ] {
            app.query = query.into();
            app.rebuild();
            let labels: Vec<_> = app.rows.iter().map(|row| row.label.as_str()).collect();
            assert!(
                labels.iter().any(|label| label.contains(found)),
                "{query}: {labels:?}"
            );
            assert!(
                !labels.iter().any(|label| label.contains(hidden)),
                "{query}: {labels:?}"
            );
        }
    }

    #[test]
    fn focus_master_selects_the_master_agent_not_the_selected_terminal() {
        // %0 is the project's selected terminal; the Master agent runs elsewhere.
        for (agent, kind) in [(2, Kind::Window), (1, Kind::Pane)] {
            let mut app = App::new(tree());
            app.panes = panes();
            app.config.master.project = "project".into();
            app.panes[agent].agents.push(crate::codex::Agent {
                question_pending: false,
                provider: Provider::Claude,
                title: "Master".into(),
                pid: 42,
                session_id: "master".into(),
                state: State::Input,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
            });
            app.rebuild();
            app.focus_master();
            let row = &app.rows[app.selected];
            assert!(row.kind == kind, "{}", row.label);
            assert!(row.members.contains(&agent));
            assert!(!row.members.contains(&0));
            assert!(app.error.is_empty());
        }
    }

    #[test]
    fn focus_master_preserves_pending_mutations_and_their_receipts() {
        let hosts = &Hosts::new("/unused".into());
        for kind in 0..3 {
            let mut app = App::new(Config {
                view: View::All,
                ..tree()
            });
            app.config.master.project = "project".into();
            app.panes = panes();
            app.query = "project".into();
            app.focus = Focus::History;
            app.rebuild();
            match kind {
                0 => {
                    let (sender, receiver) = mpsc::channel();
                    let mut dialog = crate::session_ui::Dialog::new("/tmp".into());
                    dialog.set_pending_for_test(receiver);
                    app.session_dialog = Some(dialog);
                    app.focus_master();
                    let dialog = app
                        .session_dialog
                        .as_mut()
                        .expect("pending session was dismissed");
                    sender.send(Err("receipt-kept".into())).unwrap();
                    assert_eq!(dialog.poll().unwrap().unwrap_err(), "receipt-kept");
                    assert!(!dialog.key(
                        crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
                        &app.config.keys,
                        hosts,
                    ));
                    assert!(!dialog.busy(), "uncertain creation was dispatched again");
                }
                1 => {
                    let (sender, receiver) = mpsc::channel();
                    let mut dialog =
                        crate::launch_ui::Dialog::new("project".into(), "/tmp".into(), vec![]);
                    dialog.set_pending_for_test(receiver);
                    app.launch_dialog = Some(dialog);
                    app.focus_master();
                    let dialog = app
                        .launch_dialog
                        .as_mut()
                        .expect("pending launch was dismissed");
                    sender.send(Err("receipt-kept".into())).unwrap();
                    assert!(matches!(dialog.poll(), Some(Err(error)) if error == "receipt-kept"));
                    assert!(!dialog.key(
                        crossterm::event::KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
                        &app.config.keys,
                        hosts,
                    ));
                    assert!(!dialog.busy(), "uncertain launch was dispatched again");
                }
                _ => {
                    app.open_schedules(hosts.socket());
                    let (sender, receiver) = mpsc::channel();
                    app.schedule_manager
                        .as_mut()
                        .unwrap()
                        .set_pending_for_test(receiver);
                    app.focus_master();
                    let manager = app
                        .schedule_manager
                        .as_mut()
                        .expect("pending schedule was dismissed");
                    sender.send(Err("receipt-kept".into())).unwrap();
                    manager.poll();
                    assert!(!manager.busy());
                }
            }
            assert_eq!(app.query, "project", "pending shortcut changed filters");
            assert!(app.focus == Focus::History, "pending shortcut moved focus");
            assert!(rendered(&mut app, 160, 44).contains("receipt-kept"));
            // A subsequent, explicit shortcut can dismiss the completed result.
            app.focus_master();
            assert!(app.session_dialog.is_none());
            assert!(app.launch_dialog.is_none());
            assert!(app.schedule_manager.is_none());
            assert!(app.focus == Focus::Tree);
            assert_eq!(app.rows[app.selected].label, "project");
        }
    }

    fn tracked_panes() -> Vec<Pane> {
        panes()
            .into_iter()
            .map(|mut pane| {
                pane.agents.push(crate::codex::Agent {
                    question_pending: false,
                    provider: Provider::Codex,
                    title: "Agent task".into(),
                    pid: pane.pid,
                    session_id: "thread".into(),
                    state: State::Input,
                    detail: String::new(),
                    updated_ms: 1,
                    source: "hook".into(),
                    cwd: String::new(),
                });
                pane
            })
            .collect()
    }
    /// The projects view with two projects: alpha with two tabs, the first
    /// of two panes, and beta with one.
    fn projects_fixture() -> App {
        let mut app = App::new(Config {
            view: View::All,
            sort: Sort::Name,
            icons: crate::icons::Icons::Text,
            ..Config::default()
        });
        let mut panes = tracked_panes();
        for pane in &mut panes {
            pane.session_name = "alpha".into();
        }
        panes[0].agents[0].title = "Alpha one".into();
        panes[2].agents[0].title = "Alpha two".into();
        let mut beta = panes[0].clone();
        beta.session = "$2".into();
        beta.session_name = "beta".into();
        beta.window = "@7".into();
        beta.id = "%7".into();
        beta.pid = 400;
        beta.agents[0].pid = 400;
        beta.agents[0].title = "Beta one".into();
        panes.push(beta);
        app.panes = panes;
        app.rebuild();
        app
    }

    fn labels(app: &App, rows: Vec<usize>) -> Vec<String> {
        rows.into_iter()
            .map(|index| app.rows[index].label.clone())
            .collect()
    }

    #[test]
    fn project_files_show_their_state_and_declared_agents_nest_by_their_manager() {
        use crate::project_file_ui::tests::listing;
        let folder = "/p/shop".to_owned();
        let mut app = App::new(Config {
            view: View::All,
            sort: Sort::Name,
            icons: crate::icons::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        app.teams.files =
            crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
        app.rebuild();
        // The project shows though nothing of it runs, its file's row first
        // with its agents beneath it, and the member beneath its manager.
        let shop = row_of(&app, "shop");
        let lead = crate::project_file_ui::row_key(&folder, "lead");
        let file = crate::project_file_ui::file_row_key(&folder);
        let rows: Vec<_> = app.rows[shop + 1..]
            .iter()
            .take_while(|row| row.kind != Kind::Session)
            .map(|row| (row.label.clone(), row.parent.clone()))
            .collect();
        assert_eq!(
            rows,
            [
                ("muxscope.toml".to_owned(), Some(app.rows[shop].key.clone())),
                ("Lead".to_owned(), Some(file.clone())),
                ("Backend".to_owned(), Some(lead.clone())),
                ("web".to_owned(), Some(file.clone())),
            ]
        );
        app.selected = shop;
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("shop ⚿"), "{screen}");
        assert!(screen.contains("Waiting for your trust"), "{screen}");
        assert!(
            screen
                .replace('\u{a0}', " ")
                .contains("A trust project file"),
            "{screen}"
        );
        app.selected = row_of(&app, "Backend");
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("Codex ≡ ⚿ Backend"), "{screen}");
        assert!(screen.contains("In Lead's team"), "{screen}");
        // Renaming and closing it are refused with the file's reason.
        assert!(app.named_in_file().unwrap().contains("[agents.backend]"));
        app.kill_mode(false);
        assert!(matches!(app.mode, Mode::Normal) && app.error.contains("not running"));
        // The trust key confirms with what the listing says it starts.
        app.selected = shop;
        app.project_file_mode();
        let Mode::ProjectFile(confirm) = &app.mode else {
            panic!("no confirmation: {}", app.error);
        };
        assert_eq!(confirm.decision, crate::project_file_ui::Decision::Trust);
        assert_eq!(confirm.hash, "h1");
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("Trust shop's muxscope.toml?"), "{screen}");
        assert!(
            screen.contains("Backend (backend) · Codex · in Lead's team, muted"),
            "{screen}"
        );
        assert!(
            screen.contains("nightly · cron 0 3 * * * Europe/Athens · prompts Lead"),
            "{screen}"
        );
        app.mode = Mode::Normal;
        // A listing that did not read back decides nothing.
        app.teams.files_error = Some("did not read back".into());
        app.project_file_mode();
        assert!(matches!(app.mode, Mode::Normal) && app.error == "did not read back");
        app.teams.files_error = None;
        // Trusted: a paused agent shows its state, one awaiting approval is
        // approved alone, and running ones leave no row.
        app.teams.files = crate::project_file_ui::parse(listing(
            &folder,
            "trusted",
            ["running", "paused", "awaiting_approval"],
        ))
        .unwrap();
        let web = app.teams.files[0].agents[2].clone();
        app.teams.files[0].pending = vec![crate::project_file::Pending::agent(web)];
        app.rebuild();
        assert!(app.rows.iter().all(|row| row.label != "Lead"));
        app.selected = row_of(&app, "Backend");
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("Codex ≡ ‖ Backend"), "{screen}");
        assert!(
            screen.replace('\u{a0}', " ").contains("Enter start"),
            "{screen}"
        );
        app.selected = row_of(&app, "web");
        app.project_file_mode();
        let Mode::ProjectFile(confirm) = &app.mode else {
            panic!("no confirmation: {}", app.error);
        };
        assert_eq!(
            confirm.decision,
            crate::project_file_ui::Decision::Approve(vec![("agent".into(), "web".into())])
        );
    }

    #[test]
    fn a_project_files_row_folds_by_folder_and_enter_shows_its_info() {
        use crate::project_file_ui::tests::listing;
        let folder = "/p/shop".to_owned();
        let mut app = App::new(Config {
            view: View::All,
            sort: Sort::Name,
            icons: crate::icons::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        app.teams.files =
            crate::project_file_ui::parse(listing(&folder, "untrusted", ["untrusted"; 3])).unwrap();
        app.rebuild();
        let key = crate::project_file_ui::file_row_key(&folder);
        let beneath = |app: &App| {
            let shop = row_of(app, "shop");
            app.rows[shop + 1..]
                .iter()
                .take_while(|row| row.kind != Kind::Session)
                .map(|row| row.label.clone())
                .collect::<Vec<_>>()
        };
        // Open while the file waits for trust, its state on the row.
        app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
        let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
        assert!(
            screen.contains("▾ ≡ muxscope.toml  ⚿ Waiting for trust"),
            "{screen}"
        );
        assert!(screen.contains("Enter info"), "{screen}");
        assert!(screen.contains("A trust project file"), "{screen}");
        assert_eq!(beneath(&app).len(), 4);
        // Folded by the fold key, to one row; the owner's choice is kept by
        // folder, for the loop to save.
        app.branch(false);
        assert_eq!(beneath(&app), ["muxscope.toml"]);
        assert_eq!(app.file_open.get(&folder), Some(&false));
        assert!(app.file_open_changed);
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("▸ ≡ muxscope.toml"), "{screen}");
        // Its trust key still decides from the folded row.
        app.project_file_mode();
        assert!(matches!(&app.mode, Mode::ProjectFile(confirm)
            if confirm.decision == crate::project_file_ui::Decision::Trust));
        app.mode = Mode::Normal;
        app.branch(true);
        assert_eq!(beneath(&app).len(), 4);
        // Trusted with nothing waiting: folded unless the owner opened it,
        // its paused agent inside.
        app.file_open.clear();
        app.teams.files = crate::project_file_ui::parse(listing(
            &folder,
            "trusted",
            ["running", "paused", "running"],
        ))
        .unwrap();
        app.rebuild();
        assert_eq!(beneath(&app), ["muxscope.toml"]);
        app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
        let screen = rendered(&mut app, 200, 50);
        assert!(screen.contains("▸ ≡ muxscope.toml  Trusted"), "{screen}");
        // Enter shows what it declares, its schedule in words, and the action.
        let hosts = &Hosts::new("/unused".into());
        assert_eq!(app.open_selected(hosts), None);
        assert!(matches!(&app.mode, Mode::FileInfo(shown) if *shown == folder));
        let screen = rendered(&mut app, 200, 50).replace('\u{a0}', " ");
        for shown in [
            "shop's muxscope.toml",
            "Folder   /p/shop",
            "State    Trusted",
            "Lead (lead) · Claude Code · opus · ⚑ manages a team",
            "Backend (backend) · Codex · in Lead's team, muted",
            "nightly · Every day at 03:00, Europe/Athens (0 3 * * *)",
            "prompts Lead",
            "A untrust project file, after confirming.",
            "Edit the file in its repository",
            "A untrust project file  Esc close",
        ] {
            assert!(screen.contains(shown), "{shown}\n{screen}");
        }
        app.decide_file(&folder);
        assert!(matches!(&app.mode, Mode::ProjectFile(confirm)
            if confirm.decision == crate::project_file_ui::Decision::Untrust));
        // Scrollable on a phone-sized terminal.
        app.mode = Mode::FileInfo(folder.clone());
        rendered(&mut app, 40, 14);
        assert!(app.help_max_scroll > 0);
        // From the overview: its row selected, and its info open.
        app.mode = Mode::Normal;
        app.selected = 0;
        app.open_overview(
            crate::overview_ui::Entry::ProjectFile(folder.clone()),
            hosts,
        );
        assert!(matches!(&app.mode, Mode::FileInfo(shown) if *shown == folder));
        assert_eq!(app.rows[app.selected].key, key);
    }

    #[test]
    fn the_projects_view_lists_projects_and_the_selected_ones_agents() {
        let mut app = projects_fixture();
        app.selected = 0;
        let text = rendered(&mut app, 200, 50);
        assert_eq!(app.list_panel(), Panel::Projects);
        assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta"]);
        let agents = labels(&app, app.agent_rows());
        assert_eq!(agents.len(), 2, "{agents:?}");
        assert!(agents[0].starts_with("0: Alpha one") && agents[1].starts_with("1: Alpha two"));
        assert!(
            text.contains("Alpha two") && !text.contains("Beta one"),
            "{text}"
        );
        assert!(text.contains("Projects  1/2") && text.contains("alpha · tabs / panes  0/2"));
        // Moving through the projects shows each one's agents.
        app.move_by(1);
        assert_eq!(app.rows[app.selected].label, "beta");
        let text = rendered(&mut app, 200, 50);
        assert!(
            text.contains("Beta one") && !text.contains("Alpha two"),
            "{text}"
        );
        app.move_by(1);
        assert_eq!(app.rows[app.selected].label, "beta");
        // Right goes into a project's agents, which keep to it; left comes back.
        app.move_by(-1);
        app.branch(true);
        assert_eq!(app.list_panel(), Panel::Agents);
        assert!(app.rows[app.selected].label.starts_with("0: Alpha one"));
        app.move_by(1);
        app.move_by(1);
        assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
        assert!(rendered(&mut app, 200, 50).contains("alpha · tabs / panes  2/2"));
        app.branch(false);
        assert_eq!(app.rows[app.selected].label, "alpha");
        // Back in, at the agent last selected there.
        app.branch(true);
        assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
        // A project's agents fold and unfold as in the tree, then left leaves.
        app.move_by(-1);
        app.branch(true);
        assert!(app.is_expanded(&app.rows[app.selected].key));
        assert_eq!(app.agent_rows().len(), 4);
        app.branch(false);
        assert_eq!(app.agent_rows().len(), 2);
        app.branch(false);
        assert_eq!(app.list_panel(), Panel::Projects);
        // Tab selects the next project, from either list.
        app.branch(true);
        app.move_project(1);
        assert_eq!(app.rows[app.selected].label, "beta");
        assert_eq!(app.list_panel(), Panel::Projects);
        // Hints number the focused list's own rows from its selection.
        rendered(&mut app, 200, 50);
        assert_eq!(app.jump_hints().count, 2);
        app.activate_hint(1);
        assert_eq!(app.rows[app.selected].label, "alpha");
        app.branch(true);
        rendered(&mut app, 200, 50);
        assert_eq!(app.jump_hints().count, 2);
        app.activate_hint(1);
        assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
        // Enter on an agent row opens that tab.
        assert!(!app.opens_agents());
        assert_eq!(
            app.selected_target(),
            Some(TerminalRef::new("test,1".into(), "$1:@1".into()))
        );
        app.branch(false);
        assert_eq!(
            app.selected_target(),
            Some(TerminalRef::new("test,1".into(), "$1".into()))
        );
    }

    #[test]
    fn enter_on_a_project_goes_into_its_agents_and_one_with_none_opens() {
        let hosts = &Hosts::new("/unused".into());
        let mut app = projects_fixture();
        app.selected = 0;
        assert!(app.opens_agents());
        assert_eq!(app.open_selected(hosts), None);
        assert_eq!(app.list_panel(), Panel::Agents);
        assert!(app.rows[app.selected].label.starts_with("0: Alpha one"));
        // Back out and in again, at the agent last selected there.
        app.move_by(1);
        app.branch(false);
        assert_eq!(app.open_selected(hosts), None);
        assert!(app.rows[app.selected].label.starts_with("1: Alpha two"));
        // A hint that opens at once goes in the same way.
        app.branch(false);
        app.config.confirm_jumps = false;
        rendered(&mut app, 200, 50);
        assert!(app.activate_hint(1));
        assert_eq!(app.rows[app.selected].label, "beta");
        assert_eq!(app.open_selected(hosts), None);
        assert!(app.rows[app.selected].label.starts_with("0: Beta one"));
        // A project with nothing beneath it still opens its session.
        app.panes
            .extend(panes().into_iter().take(1).map(|mut pane| {
                pane.session = "$3".into();
                pane.session_name = "quiet".into();
                pane
            }));
        app.agent_filter = View::Agents;
        app.clear_filters();
        let quiet = app
            .rows
            .iter()
            .position(|row| row.label == "quiet")
            .unwrap();
        app.selected = quiet;
        if app.beneath(quiet).is_empty() {
            assert!(!app.opens_agents());
        }
        // The tree's projects open as before.
        app.config.layout = crate::chooser_layout::Layout::tree();
        app.rebuild();
        app.selected = 0;
        assert!(!app.opens_agents());
    }

    #[test]
    fn projects_count_their_agents_by_state_beside_their_names() {
        let mut app = projects_fixture();
        app.panes[2].agents[0].state = State::Running;
        app.server = "/tmp/muxscope-test,200,2000".into();
        app.update_history(vec![gone(&app.panes[0])]);
        app.rebuild();
        let alpha = app.project_rows()[0];
        let beta = app.project_rows()[1];
        // Approval, input, running, idle, unknown, exited.
        assert_eq!(app.project_counts(alpha), [0, 2, 1, 0, 0, 1]);
        assert_eq!(app.project_counts(beta), [0, 1, 0, 0, 0, 0]);
        app.selected = alpha;
        let text = rendered(&mut app, 200, 50);
        let line = |name: &str| {
            text.lines()
                .find(|line| line.contains(&format!(" {name} ")) && line.contains(" ?"))
                .unwrap_or_else(|| panic!("{name}: {text}"))
                .to_owned()
        };
        let (alpha_line, beta_line) = (line("alpha"), line("beta"));
        // The count, then its state's icon.
        assert!(alpha_line.contains("1 ▶"), "{alpha_line}");
        // Beside the name, only the states a project has.
        assert!(
            alpha_line.contains(" alpha  2 ?  1 ▶  1 × "),
            "{alpha_line}"
        );
        assert!(beta_line.contains(" beta  1 ? "), "{beta_line}");
    }

    #[test]
    fn a_projects_live_agents_then_its_exited_ones_each_most_recent_first() {
        let mut app = projects_fixture();
        // Live tabs 3 and 4, tab 4's agent the more recent; a plain tab 5;
        // conversations that exited in tabs 1 and 2, tab 2's the more recent.
        for pane in &mut app.panes[..3] {
            pane.window_index += 3;
            pane.agents[0].updated_ms = 10;
        }
        app.panes[2].agents[0].updated_ms = 20;
        let mut shell = app.panes[0].clone();
        shell.window = "@5".into();
        shell.window_index = 5;
        shell.window_name = "shell".into();
        shell.id = "%50".into();
        shell.pid = 500;
        shell.agents.clear();
        app.panes.push(shell);
        app.server = "/tmp/muxscope-test,200,2000".into();
        let exited = |tab: &str, title: &str, time: i64, pid: u32| {
            let mut entry = gone(&app.panes[0]);
            entry.tab = tab.into();
            entry.title = title.into();
            entry.updated_ms = time;
            entry.pid = pid;
            entry.session_id = title.into();
            entry
        };
        let entries = vec![
            exited("1: older", "Older", 5, 901),
            exited("2: newer", "Newer", 8, 902),
        ];
        app.update_history(entries);
        app.selected = 0;
        let agents = labels(&app, app.agent_rows());
        assert_eq!(agents.len(), 5, "{agents:?}");
        assert!(agents[0].starts_with("4: Alpha two"), "{agents:?}");
        assert!(agents[1].starts_with("3: Alpha one"), "{agents:?}");
        assert!(agents[2].starts_with("5: shell"), "{agents:?}");
        assert_eq!(agents[3..], ["2: Newer", "1: Older"]);
        // Activity reorders them.
        app.panes[0].agents[0].updated_ms = 30;
        app.rebuild();
        assert!(labels(&app, app.agent_rows())[0].starts_with("3: Alpha one"));
        // The tree keeps tab order, exited conversations at their recorded tabs.
        app.config.layout = crate::chooser_layout::Layout::tree();
        app.rebuild();
        let alpha = app
            .rows
            .iter()
            .position(|row| row.label == "alpha")
            .unwrap();
        assert_eq!(app.rows[alpha + 1].label, "1: Older");
        assert_eq!(app.rows[alpha + 2].label, "2: Newer");
    }

    #[test]
    fn the_projects_view_previews_only_a_live_agent() {
        let mut app = projects_fixture();
        app.selected = 0;
        assert!(!app.previews_selection());
        assert!(!app.preview_visible(200, 50));
        app.branch(true);
        assert!(app.previews_selection() && app.preview_visible(200, 50));
        // History previews its live agents, not its exited ones.
        app.update_history(vec![
            activity(&app.panes[0], State::Input, 2),
            gone(&app.panes[2]),
        ]);
        app.focus = Focus::History;
        for (row, &index) in app.history_rows.clone().iter().enumerate() {
            app.history_selected = row;
            assert_eq!(app.previews_selection(), !app.history[index].exited);
        }
        // The tree previews any pane, as before.
        app.focus = Focus::Tree;
        app.config.layout = crate::chooser_layout::Layout::tree();
        app.rebuild();
        app.selected = 0;
        assert!(app.previews_selection());
    }

    #[test]
    fn the_projects_view_searches_the_list_it_is_in() {
        let mut app = projects_fixture();
        let search = |app: &mut App, query: &str| {
            app.query = query.into();
            app.rebuild();
            app.select_search_match();
        };
        // Among the projects, a search matches their names and stays there.
        app.selected = app.project_rows()[0];
        app.begin_search();
        search(&mut app, "alpha one");
        assert!(
            app.project_rows().is_empty(),
            "an agent's title is no project's name"
        );
        search(&mut app, "bet");
        assert_eq!(labels(&app, app.project_rows()), ["beta"]);
        assert_eq!(app.list_panel(), Panel::Projects);
        assert_eq!(app.rows[app.selected].label, "beta");
        app.clear_filters();
        // In a project's agents, a search begins afresh and filters only them.
        app.selected = app.project_rows()[0];
        app.enter_agents();
        app.begin_search();
        search(&mut app, "two");
        assert_eq!(app.list_panel(), Panel::Agents);
        assert!(app.rows[app.selected].label.contains("Alpha two"));
        assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta"]);
        assert_eq!(labels(&app, app.agent_rows()).len(), 1);
        // With no match the project stays selected, and says so.
        search(&mut app, "nothing");
        assert_eq!(app.rows[app.selected].label, "alpha");
        let text = rendered(&mut app, 200, 50);
        assert!(text.contains("Nothing in this project matches."), "{text}");
        search(&mut app, "two");
        assert!(app.rows[app.selected].label.contains("Alpha two"));
        // Esc in the agents goes back to their project; there it clears.
        assert!(app.leave_agents());
        assert_eq!(app.rows[app.selected].label, "alpha");
        assert!(!app.leave_agents());
    }

    #[test]
    fn escape_in_the_projects_view_shows_every_project() {
        let mut app = projects_fixture();
        app.selected = app.project_rows()[1];
        app.begin_search();
        app.query = "beta".into();
        app.rebuild();
        assert_eq!(labels(&app, app.project_rows()), ["beta"]);
        // A project with no agent is listed once filters are cleared.
        app.panes.extend(panes().into_iter().map(|mut pane| {
            pane.session = "$3".into();
            pane.session_name = "quiet".into();
            pane.server = "test,1".into();
            pane
        }));
        app.agent_filter = View::Agents;
        app.clear_filters();
        assert_eq!(labels(&app, app.project_rows()), ["alpha", "beta", "quiet"]);
        assert_eq!(app.rows[app.selected].label, "beta");
        app.move_project(1);
        assert_eq!(app.rows[app.selected].label, "quiet");
        let text = rendered(&mut app, 200, 50);
        assert!(
            text.contains("tab 0") && !text.contains("No agents"),
            "{text}"
        );
    }

    #[test]
    fn the_default_layout_puts_projects_and_agents_left_and_history_and_preview_right() {
        let mut app = projects_fixture();
        app.selected = 0;
        app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
        // Over a project, history takes the whole column.
        let text = rendered(&mut app, 200, 50);
        assert!(text.contains("Activity history") && !text.contains("Preview"));
        assert_eq!(app.preview_area, Rect::default());
        assert_eq!(
            app.history_area.height,
            app.projects_area.height + app.tree_area.height + 2
        );
        // Over an agent, the preview is beneath it.
        app.branch(true);
        let text = rendered(&mut app, 200, 50);
        assert!(text.contains("Activity history") && text.contains("Preview"));
        assert_eq!(app.projects_area.x, app.tree_area.x);
        assert!(app.tree_area.y > app.projects_area.y + app.projects_area.height);
        assert!(app.history_area.x > app.projects_area.x + app.projects_area.width);
        assert_eq!(app.preview_area.x, app.history_area.x);
        assert!(app.preview_area.y > app.history_area.y + app.history_area.height);
        // Narrower than the preview's least width, history takes its column.
        rendered(&mut app, 110, 40);
        assert_eq!(app.preview_area, Rect::default());
        assert_eq!(
            app.history_area.height,
            app.projects_area.height + app.tree_area.height + 2
        );
        // Without history, the preview does.
        app.config.history.enabled = false;
        rendered(&mut app, 200, 50);
        assert_eq!(app.history_area, Rect::default());
        assert!(app.preview_area.height > 35);
        // The tree layout, from the configuration.
        let config: Config = toml::from_str(
            "[layout]\ncolumns = [{ panels = ['tree', 'history'] }, { width = 40, panels = ['preview'] }]",
        )
        .unwrap();
        app.config.layout = config.layout;
        app.config.history.enabled = true;
        app.rebuild();
        rendered(&mut app, 200, 50);
        assert_eq!(app.projects_area, Rect::default());
        assert_eq!(app.list_panel(), Panel::Tree);
        assert!(app.history_area.y > app.tree_area.y && app.preview_area.x > app.tree_area.x);
        assert_eq!(app.preview_area.x, 121);
    }

    #[test]
    fn compact_projects_view_shows_the_projects_or_one_projects_agents() {
        let mut app = projects_fixture();
        app.selected = 0;
        app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
        let text = rendered(&mut app, 40, 24);
        assert!(
            text.contains("Projects") && text.contains("History"),
            "{text}"
        );
        assert!(text.contains("alpha") && text.contains("beta") && !text.contains("Alpha two"));
        assert!(text.contains("Enter g ?"), "{text}");
        assert_eq!(app.tree_area, Rect::default());
        assert!(app.projects_area.height > 0 && app.history_area.height > 0);
        app.branch(true);
        let text = rendered(&mut app, 40, 24);
        assert!(text.contains(" alpha ") && text.contains("Alpha two") && !text.contains("beta"));
        assert!(text.contains("Left g ?"), "{text}");
        assert_eq!(app.projects_area, Rect::default());
        assert!(app.tree_area.height > 0);
        app.branch(false);
        rendered(&mut app, 40, 24);
        assert!(app.projects_area.height > 0 && app.tree_area == Rect::default());
    }

    #[test]
    fn the_footer_names_the_way_to_the_other_list() {
        let mut app = projects_fixture();
        app.selected = 0;
        let footer = |app: &mut App| rendered(app, 200, 50).replace('\u{a0}', " ");
        let text = footer(&mut app);
        assert!(
            text.contains("g projects/history") && text.contains("Enter agents"),
            "{text}"
        );
        assert!(!text.contains("Left/h projects") && !text.contains("Enter open"));
        app.branch(true);
        let text = footer(&mut app);
        assert!(text.contains("Enter open"), "{text}");
        assert!(
            text.contains("g agents/history") && text.contains("Left/h projects"),
            "{text}"
        );
        app.focus = Focus::History;
        assert!(!footer(&mut app).contains("Left/h projects"));
    }

    #[test]
    fn a_layout_that_makes_no_sense_falls_back_and_says_why() {
        let config: Config =
            toml::from_str("view = 'all'\n[layout]\ncolumns = [{ panels = ['agents'] }]").unwrap();
        assert!(config.layout.projects());
        let mut app = App::new(config);
        app.panes = tracked_panes();
        app.rebuild();
        let said = "[layout] lists agents without projects; using the default layout";
        assert!(rendered(&mut app, 200, 50).contains(said));
        assert!(rendered(&mut app, 60, 30).contains("using the default"));
    }

    #[test]
    fn stop_targets_the_selection_or_every_tagged_row_without_duplicates() {
        // Live PIDs, so each target pins a real process start.
        let live = [std::process::id(), std::os::unix::process::parent_id()];
        let mut app = App::new(Config {
            view: View::All,
            ..tree()
        });
        app.panes = tracked_panes();
        for (index, pane) in app.panes.iter_mut().enumerate() {
            pane.agents[0].pid = live[index % 2];
        }
        app.rebuild();
        let pids = |app: &App| match &app.mode {
            Mode::Stop(targets) => {
                let mut pids: Vec<u32> = targets.iter().map(|t| t.pid).collect();
                pids.sort_unstable();
                pids
            }
            _ => Vec::new(),
        };
        let first = app
            .rows
            .iter()
            .position(|row| row.kind != Kind::Session && row.members.len() == 1)
            .unwrap();
        app.selected = first;
        app.stop_mode();
        let expected = app.panes[app.rows[first].members[0]].agents[0].pid;
        assert_eq!(pids(&app), [expected]);
        app.mode = Mode::Normal;
        app.tags = app.rows.iter().map(|row| row.key.clone()).collect();
        app.stop_mode();
        let mut all = live.to_vec();
        all.sort_unstable();
        assert_eq!(pids(&app), all);
        app.mode = Mode::Normal;
        app.tags.clear();
        app.panes.iter_mut().for_each(|pane| pane.agents.clear());
        app.rebuild();
        app.stop_mode();
        assert!(matches!(app.mode, Mode::Normal) && !app.error.is_empty());
    }

    #[test]
    fn the_overview_stops_or_closes_only_its_selected_agent() {
        let live = [std::process::id(), std::os::unix::process::parent_id()];
        let mut app = App::new(Config {
            view: View::All,
            ..tree()
        });
        app.panes = tracked_panes();
        for (index, pane) in app.panes.iter_mut().enumerate() {
            pane.agents[0].pid = live[index % 2];
        }
        app.rebuild();
        // Tagged rows are not what the overview acts on.
        app.tags = app.rows.iter().map(|row| row.key.clone()).collect();
        let tagged = app.tags.clone();
        let pane = app.panes[1].clone();
        let entry = crate::overview_ui::Entry::Agent {
            pid: pane.agents[0].pid,
            provider: pane.agents[0].provider.as_str().into(),
            pane: pane.id.clone(),
            exited: false,
        };
        let socket = std::path::Path::new("/nonexistent");
        app.overview_action(Action::Stop, entry.clone(), socket);
        let Mode::Stop(targets) = &app.mode else {
            panic!("no stop confirmation: {}", app.error)
        };
        assert_eq!(
            targets.iter().map(|t| t.pid).collect::<Vec<_>>(),
            [pane.agents[0].pid]
        );
        assert_eq!(app.tags, tagged, "tags are kept");
        app.mode = Mode::Normal;
        app.overview_action(Action::Close, entry.clone(), socket);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("no close confirmation: {}", app.error)
        };
        assert!(Deletion::contains(&deletion.targets, &pane));
        assert!(
            app.panes
                .iter()
                .filter(|other| other.id != pane.id)
                .all(|other| !Deletion::contains(&deletion.targets, other))
        );
        app.mode = Mode::Normal;
        // Rename asks for the agent's own name, starting from its title.
        app.overview_action(Action::Rename, entry, socket);
        let Mode::Name { key, input } = &app.mode else {
            panic!("no rename: {}", app.error)
        };
        let agent = &pane.agents[0];
        assert_eq!(
            *key,
            crate::names::key(agent.provider, agent.pid, &agent.session_id)
        );
        assert_eq!(*input, agent.title);
        app.mode = Mode::Normal;
        let gone = crate::overview_ui::Entry::Agent {
            pid: 1,
            provider: "codex".into(),
            pane: "%404".into(),
            exited: false,
        };
        app.overview_action(Action::Stop, gone, socket);
        assert!(matches!(app.mode, Mode::Normal) && !app.error.is_empty());
    }

    fn activity(pane: &Pane, state: State, time: i64) -> crate::history::Entry {
        crate::history::Entry {
            server: pane.server.clone(),
            boot: muxscope_ui_common::process::boot_id().into(),
            managed: pane.managed_project.is_some(),
            pane: pane.id.clone(),
            tmux_session: pane.session.clone(),
            provider: "codex".into(),
            pid: pane.pid,
            process_start: "1".into(),
            session_id: "thread".into(),
            session_profile_id: None,
            state,
            activity: None,
            detail: String::new(),
            updated_ms: time,
            title: "Agent task".into(),
            project: pane.project().to_owned(),
            tab: pane.window_name.clone(),
            cwd: pane.cwd.clone(),
            session_file: String::new(),
            exited: false,
        }
    }

    /// An exited conversation in `pane`'s project, of another process.
    fn gone(pane: &Pane) -> crate::history::Entry {
        let mut entry = archived(pane);
        entry.pid = 999;
        entry.session_id = "gone".into();
        entry.tab = "9: gone".into();
        entry
    }

    fn archived(pane: &Pane) -> crate::history::Entry {
        let mut entry = activity(pane, State::Input, 10);
        entry.server = "/tmp/muxscope-test,100,1000".into();
        entry.tab = format!("{}: {}", pane.window_index, pane.window_name);
        entry.exited = true;
        entry
    }

    #[test]
    fn an_exited_agent_without_a_tab_or_title_is_named_by_its_provider() {
        let app = App::new(tree());
        let mut entry = archived(&panes()[0]);
        entry.server.clear();
        entry.tab.clear();
        entry.title.clear();
        assert_eq!(app.history_label(&entry, false), "project (exited) / Codex");
        assert_eq!(app.history_label(&entry, true), "project Codex (exited)");
    }

    #[test]
    fn a_finished_deletion_says_what_it_did() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.selected = 0;
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing confirmation: {}", app.error)
        };
        let mut deletion = deletion.clone();
        deletion.entries.clear();
        assert_eq!(deletion_done(&deletion), "Closed 3 terminals");
        // Only topics left to delete are said to wait on the messaging worker.
        let entry = activity(&app.panes[0], State::Idle, 0);
        deletion.entries.push((entry.clone(), Vec::new()));
        assert_eq!(
            deletion_done(&deletion),
            "Closed 3 terminals and deleted 1 conversation"
        );
        let topic = |thread: &str| -> crate::lifecycle::TopicRef {
            serde_json::from_value(serde_json::json!(
                {"account": "a", "owner": "o", "destination": {"channel": "c", "thread": thread}}
            ))
            .unwrap()
        };
        let place = |platform: &str| crate::lifecycle::Place {
            platform: platform.into(),
            name: "project / Agent".into(),
        };
        deletion.entries.push((entry, vec![topic("7"), topic("8")]));
        deletion.places = vec![(topic("7"), place("telegram")), (topic("8"), place("app"))];
        deletion.targets.clear();
        assert_eq!(
            deletion_done(&deletion),
            "Deleted 2 conversations; the messaging worker has yet to delete 1 Telegram topic and 1 app chat"
        );
    }

    #[test]
    fn closing_the_choosers_own_terminal_is_refused_before_confirming() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        // The chooser runs in the project's first pane.
        app.panes[0].pid = std::process::id();
        app.rebuild();
        app.selected = 0;
        app.kill_mode(false);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(
            app.error,
            "That includes the chooser's own terminal; close it from another one."
        );
    }

    #[test]
    fn project_confirmation_rejects_added_members_and_linked_memberships() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.selected = 0;
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing confirmation")
        };
        assert!(deletion.validate_members(&app.panes).is_ok());
        let mut added = app.panes[0].clone();
        added.id = "%99".into();
        added.window = "@99".into();
        let mut current = app.panes.clone();
        current.push(added);
        assert!(deletion.validate_members(&current).is_err());
        let mut linked = app.panes[0].clone();
        linked.session = "$2".into();
        linked.session_name = "unselected".into();
        let mut current = app.panes.clone();
        current.push(linked);
        assert!(deletion.validate_members(&current).is_err());
        app.mode = Mode::Normal;
        app.panes = current;
        app.rebuild();
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == "project")
            .unwrap();
        app.kill_mode(false);
        assert!(matches!(app.mode, Mode::Normal));
        assert!(app.error.contains("unselected linked project"));
        app.tags = app
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Session)
            .map(|row| row.key.clone())
            .collect();
        app.kill_mode(true);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing linked confirmation")
        };
        assert!(deletion.validate_members(&app.panes).is_ok());
    }

    #[test]
    fn managed_window_does_not_claim_same_index_ordinary_archive() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        let ordinary = panes().remove(0);
        app.history.push(archived(&ordinary));
        let mut managed = ordinary;
        managed.managed_project = Some("project".into());
        managed.session = "$9".into();
        managed.session_name = "muxscope-managed".into();
        managed.window = "@99".into();
        managed.id = "%99".into();
        app.panes.push(managed);
        app.rebuild();
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Window && row.pane.is_some())
            .unwrap();
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing confirmation")
        };
        assert!(deletion.entries.is_empty());
        assert!(Deletion::contains(&deletion.targets, &app.panes[0]));
    }

    #[test]
    fn native_managed_archive_does_not_hide_or_claim_renumbered_ordinary_window() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        let mut ordinary = panes().remove(0);
        ordinary.window_index = 0;
        let mut archive = archived(&ordinary);
        archive.managed = true;
        archive.tab = "0: Agents".into();
        app.history.push(archive);
        app.panes.push(ordinary);
        for command in ["fish", "sleep"] {
            app.panes[0].command = command.into();
            app.rebuild();
            assert!(app.rows.iter().any(|row| row.archive == Some(0)));
            assert!(app.rows.iter().any(|row| {
                row.kind == Kind::Pane && row.target(&app.panes) == Some(app.panes[0].location())
            }));
            app.selected = app
                .rows
                .iter()
                .position(|row| {
                    row.kind == Kind::Window && row.pane == Some(0) && row.archive.is_none()
                })
                .unwrap();
            assert!(app.selected_target().is_some());
            app.kill_mode(false);
            let Mode::Kill { deletion, .. } = &app.mode else {
                panic!("missing ordinary-window confirmation");
            };
            assert!(deletion.entries.is_empty());
            app.mode = Mode::Normal;
        }
    }

    #[test]
    fn project_shell_appearance_preserves_selection_tags_and_expansion() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Sessions,
            ..tree()
        });
        let mut managed = panes().remove(0);
        managed.managed_project = Some("project".into());
        managed.session = "$9".into();
        managed.session_name = "muxscope-managed".into();
        managed.window = "@99".into();
        managed.id = "%99".into();
        app.panes.push(managed);
        app.rebuild();
        let header = app.rows[0].key.clone();
        app.expanded.insert(header.clone(), true);
        app.expanded
            .insert(format!("{header}\x1f{:?}/@99", app.panes[0].server), true);
        app.tags.insert(header);
        app.rebuild();
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Pane)
            .unwrap();
        let exact = app.selected_target();
        app.panes.push(panes().remove(0));
        app.rebuild();
        assert_eq!(app.selected_target(), exact);
        let header = app
            .rows
            .iter()
            .find(|row| row.kind == Kind::Session)
            .unwrap();
        assert!(app.tags.contains(&header.key));
        assert!(app.is_expanded(&header.key));
        assert!(app.is_expanded(&format!("{}\x1f{:?}/@99", header.key, app.panes[0].server)));
        app.panes.pop();
        app.rebuild();
        assert_eq!(app.selected_target(), exact);
        assert!(app.tags.contains(&app.rows[0].key));
    }

    #[test]
    fn archives_replace_shell_tabs_without_becoming_live_targets() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            confirm_jumps: false,
            relative_jumps: false,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        app.panes = panes();
        let entry = archived(&app.panes[0]);
        app.update_history(vec![entry.clone()]);
        app.selected = app
            .rows
            .iter()
            .position(|row| row.archive.is_some())
            .unwrap();
        assert_eq!(app.rows[app.selected].label, "0: Agent task");
        assert!(app.selected_pane().is_none());
        assert!(app.selected_target().is_none());
        assert_eq!(app.selected_entry().unwrap().agent_key(), entry.agent_key());
        assert!(app.activate_hint(app.selected));
        app.kill_mode(false);
        assert!(
            matches!(&app.mode, Mode::Kill { deletion, .. } if deletion.targets.is_empty()
            && deletion.entries.len() == 1 && deletion.entries[0].0.agent_key() == entry.agent_key())
        );
        app.tags.insert(app.rows[app.selected].key.clone());
        app.kill_mode(true);
        assert!(
            matches!(&app.mode, Mode::Kill { deletion, .. } if deletion.targets.is_empty()
            && deletion.entries.len() == 1 && deletion.entries[0].0.agent_key() == entry.agent_key())
        );
        assert!(!app.rows.iter().any(|row| {
            row.pane.is_some_and(|i| app.panes[i].window_index == 0) && row.kind != Kind::Session
        }));
        let live = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Window && row.archive.is_none())
            .unwrap();
        app.selected = live;
        assert_eq!(
            app.selected_target(),
            Some(TerminalRef::new("test,1".into(), "$1:@1".into()))
        );

        // A real process owns the entire tab, even when a search hides it.
        app.panes[1].command = "sleep".into();
        app.query = entry.title.clone();
        app.rebuild();
        assert!(!app.rows.iter().any(|row| row.archive.is_some()));
        assert_eq!(app.history.len(), 1);
        app.focus = Focus::History;
        assert_eq!(app.selected_entry().unwrap().agent_key(), entry.agent_key());
        assert!(app.selected_target().is_none());
        app.panes[1].dead = true;
        app.rebuild();
        assert!(app.rows.iter().any(|row| row.archive.is_some()));
    }

    #[test]
    fn archive_locations_survive_closed_projects_and_reused_tmux_ids() {
        let mut app = App::new(tree());
        app.server = "/tmp/muxscope-test,200,2000".into();
        let mut entry = archived(&panes()[0]);
        entry.tab = "7: editor".into();
        app.update_history(vec![entry.clone()]);
        assert_eq!(
            app.rows
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            ["project", "7: Agent task"]
        );
        assert!(app.rows.iter().all(|row| row.target(&app.panes).is_none()));
        app.selected = 1;
        let key = app.rows[app.selected].key.clone();
        let mut unrelated = tracked_panes().remove(0);
        unrelated.session_name = "different-project".into();
        app.panes.push(unrelated);
        app.rebuild();
        assert_eq!(app.rows[app.selected].key, key);
        assert!(app.selected_pane().is_none());
        app.move_project(1);
        assert_eq!(app.rows[app.selected].label, "different-project");

        // Restoring a project's name changes its live IDs, not archive selection.
        app.panes[0].session_name = entry.project.clone();
        app.panes[0].session = "$99".into();
        app.selected = app.rows.iter().position(|row| row.key == key).unwrap();
        app.rebuild();
        assert_eq!(app.rows[app.selected].key, key);
        assert_eq!(
            app.rows[app.selected].parent,
            Some(project_key(&entry.project, &app.panes))
        );
    }

    #[test]
    fn archive_refresh_and_deletion_preserve_other_conversations() {
        let mut app = App::new(tree());
        app.server = "/tmp/muxscope-test,200,2000".into();
        let first = archived(&panes()[0]);
        let mut second = archived(&panes()[2]);
        second.title = "Another task".into();
        second.session_id = "another-thread".into();
        app.update_history(vec![first.clone(), second.clone()]);
        app.selected = app
            .rows
            .iter()
            .position(|row| row.label == "1: Another task")
            .unwrap();
        app.update_history(vec![second.clone(), first.clone()]);
        assert_eq!(
            app.selected_entry().unwrap().agent_key(),
            second.agent_key()
        );
        app.remove_history(&first);
        assert_eq!(
            app.selected_entry().unwrap().agent_key(),
            second.agent_key()
        );
        assert_eq!(app.history.len(), 1);
        app.update_history(vec![first, second.clone()]);
        assert_eq!(app.history.len(), 1);
        assert_eq!(
            app.selected_entry().unwrap().agent_key(),
            second.agent_key()
        );
    }

    #[test]
    fn archive_tree_uses_provider_search_and_namespace_filters_not_history_visibility() {
        let mut app = App::new(tree());
        app.server = "/tmp/muxscope-test,200,2000".into();
        app.config.history.enabled = false;
        app.config.history.events.clear();
        let entry = archived(&panes()[0]);
        let mut foreign = entry.clone();
        foreign.server = "/tmp/other-socket,100,1000".into();
        foreign.title = "Foreign archive".into();
        let mut unlocated = entry.clone();
        unlocated.pid += 10;
        unlocated.tab = "editor".into();
        unlocated.title = "No recorded index".into();
        app.update_history(vec![entry, foreign, unlocated]);
        assert_eq!(
            app.rows.iter().filter(|row| row.archive.is_some()).count(),
            1
        );
        app.agent_filter = View::Omp;
        app.rebuild();
        assert!(app.rows.is_empty());
        app.agent_filter = View::Codex;
        app.query = "agent task project".into();
        app.rebuild();
        assert_eq!(app.rows[1].label, "0: Agent task");
        app.query = "missing".into();
        app.rebuild();
        assert!(app.rows.is_empty());
    }

    #[test]
    fn hiding_exited_conversations_empties_the_tree_and_history_of_them() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        app.update_history(vec![archived(&panes()[0])]);
        let archives = |app: &App| app.rows.iter().filter(|row| row.archive.is_some()).count();
        assert_eq!(app.history_rows.len(), 1);
        assert_eq!(archives(&app), 1);
        app.hide_exited = true;
        app.rebuild();
        assert!(app.history_rows.is_empty());
        assert_eq!(archives(&app), 0);
        // Opened from the overview by name, it shows again for this chooser.
        let entry = app.history[0].clone();
        let hosts = &Hosts::new("/unused".into());
        let opened = app.open_overview(
            crate::overview_ui::Entry::Agent {
                pid: entry.pid,
                provider: entry.provider.clone(),
                pane: String::new(),
                exited: true,
            },
            hosts,
        );
        assert!(opened.is_none() && !app.hide_exited);
        assert_eq!(app.history_rows[app.history_selected], 0);
        assert!(app.notice.ends_with("(exited)."), "{}", app.notice);
    }

    #[test]
    fn an_ended_agent_on_the_board_is_restored_or_deleted_by_its_conversation() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        let mut other = archived(&panes()[0]);
        other.pid += 10;
        other.session_id = "other-session".into();
        let entry = archived(&panes()[0]);
        app.update_history(vec![other, entry.clone()]);
        app.hide_exited = true;
        app.rebuild();
        let key = muxscope_protocol::conversation_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
            &entry.session_id,
        );
        let hosts = &Hosts::new("/unused".into());
        // Enter selects its history row, where Enter restores it.
        let opened = app.open_overview(crate::overview_ui::Entry::Ended(key.clone()), hosts);
        assert!(opened.is_none() && !app.hide_exited && app.focus == Focus::History);
        let selected = app.history_rows[app.history_selected];
        assert_eq!(app.history[selected].pid, entry.pid);
        assert!(app.notice.starts_with("Enter restores"), "{}", app.notice);
        // Its close asks to delete it from the history; nothing else acts.
        let socket = std::path::Path::new("/unused");
        app.overview_action(
            Action::Stop,
            crate::overview_ui::Entry::Ended(key.clone()),
            socket,
        );
        assert!(app.error.contains("has ended"), "{}", app.error);
        app.error.clear();
        app.overview_action(Action::Close, crate::overview_ui::Entry::Ended(key), socket);
        assert!(matches!(app.mode, Mode::Kill { .. }), "{}", app.error);
        // A conversation the history no longer has is said to be gone.
        app.mode = Mode::Normal;
        app.overview_action(
            Action::Close,
            crate::overview_ui::Entry::Ended("conversation:gone".into()),
            socket,
        );
        assert_eq!(app.error, "That conversation is no longer in the history.");
        app.error.clear();
        assert!(
            app.open_overview(
                crate::overview_ui::Entry::Ended("conversation:gone".into()),
                hosts
            )
            .is_none()
        );
        assert!(app.error.contains("not visible"), "{}", app.error);
    }

    #[test]
    fn archive_rows_render_muted_with_restore_guidance_in_compact_and_full_views() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.server = "/tmp/muxscope-test,200,2000".into();
        app.config.history.enabled = false;
        app.update_history(vec![archived(&panes()[0])]);
        app.selected = 1;
        for (width, height) in [(80, 24), (160, 40)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let buffer = terminal.backend().buffer();
            let row = app.tree_area.y + 1;
            let text: String = (app.tree_area.x..app.tree_area.right())
                .map(|x| buffer[(x, row)].symbol())
                .collect();
            let start = text.find("0: Agent task (exited)").unwrap();
            assert_eq!(buffer[(app.tree_area.x + start as u16, row)].fg, MUTED);
            let provider = text.find(app.icons.provider(Provider::Codex).0).unwrap();
            assert!(provider < start);
            assert_eq!(buffer[(app.tree_area.x + provider as u16, row)].fg, MUTED);
            let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
            assert!(!text.contains("Preview · %"));
        }
    }

    fn rendered(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(width as usize)
            .map(|line| line.iter().map(|cell| cell.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn provider_view_cycle_filters_tree_and_history_consistently() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        let base = panes().remove(0);
        for (index, provider) in Provider::ALL.into_iter().enumerate() {
            let mut pane = base.clone();
            pane.id = format!("%{index}");
            pane.index = index as u32;
            pane.pid = 100 + index as u32;
            pane.agents.push(crate::codex::Agent {
                question_pending: false,
                provider,
                title: format!("{provider} task"),
                pid: pane.pid,
                session_id: provider.to_string(),
                state: State::Input,
                detail: String::new(),
                updated_ms: 1,
                source: "hook".into(),
                cwd: String::new(),
            });
            let mut entry = activity(&pane, State::Input, 1);
            entry.provider = provider.to_string();
            app.history.push(entry);
            app.panes.push(pane);
        }
        let mut terminal = base;
        terminal.id = "%6".into();
        terminal.index = 6;
        app.panes.push(terminal);
        for (view, expected) in [
            ("all", vec![0, 1, 2, 3, 4, 5, 6]),
            ("agents", vec![0, 1, 2, 3, 4, 5]),
            ("codex", vec![0]),
            ("omp", vec![1]),
            ("claude", vec![2]),
            ("opencode", vec![3]),
            ("gemini", vec![4]),
            ("aider", vec![5]),
        ] {
            let config: Config = toml::from_str(&format!("view = '{view}'")).unwrap();
            assert_eq!(app.agent_filter, config.view);
            app.rebuild();
            let visible_panes: Vec<_> = app
                .rows
                .iter()
                .filter(|row| row.kind == Kind::Pane)
                .map(|row| app.panes[row.pane.unwrap()].id.as_str())
                .collect();
            let expected_panes: Vec<_> = expected.iter().map(|i| format!("%{i}")).collect();
            assert_eq!(visible_panes, expected_panes, "{view}");
            let visible_history: Vec<_> = app
                .history_rows
                .iter()
                .map(|index| app.history[*index].pane.as_str())
                .collect();
            let expected_history: Vec<_> = expected
                .iter()
                .filter(|i| **i < 6)
                .map(|i| format!("%{i}"))
                .collect();
            assert_eq!(visible_history, expected_history, "{view}");
            app.agent_filter = app.agent_filter.next();
        }
        assert_eq!(app.agent_filter, View::All);
    }

    #[test]
    fn compact_preserves_names_statuses_history_and_navigation_after_resizing() {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        app.panes[0].agents[0].title = "Build dashboard".into();
        app.rebuild();
        app.update_history(vec![
            activity(&app.panes[0], State::Input, 1),
            activity(&app.panes[1], State::Approval, 2),
        ]);
        let text = rendered(&mut app, 40, 24);
        assert!(text.contains("Sessions") && text.contains("History"));
        assert!(text.contains("? project:0"));
        assert_eq!(app.tree_area.height + app.history_area.height, 22);
        assert_eq!(app.tree_area.width, 40);
        for auxiliary in [
            "MUXSCOPE",
            "Projects / tabs / panes",
            "Activity history",
            "/tmp/project",
            "ready for you",
            "move",
            "Preview",
        ] {
            assert!(!text.contains(auxiliary), "{auxiliary}");
        }
        app.activate_hint(1);
        let target = app.selected_target();
        let text = rendered(&mut app, 160, 44);
        assert!(text.contains("MUXSCOPE") && text.contains("Preview"));
        assert_eq!(app.selected_target(), target);
        app.focus = Focus::History;
        rendered(&mut app, 40, 24);
        app.activate_hint(1);
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        assert_eq!(app.selected_target(), Some(app.panes[1].location()));
        assert_eq!(app.jump_hints().label(1), "0");
        assert_eq!(app.preview_area, Rect::default());
        rendered(&mut app, 160, 44);
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        assert!(app.preview_area.width > 0);
    }

    #[test]
    fn typing_a_search_shows_only_the_keys_that_act_while_typing() {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.mode = Mode::Search;
        let text = rendered(&mut app, 160, 44).replace('\u{a0}', " ");
        assert!(
            text.contains(
                "Enter keep filter  Esc clear  Down move  Tab project  Ctrl+u clear text"
            ),
            "{text}"
        );
        assert!(!text.contains("new agent") && !text.contains("Down/j"));
        app.mode = Mode::Normal;
        assert!(
            rendered(&mut app, 160, 44)
                .replace('\u{a0}', " ")
                .contains("n new agent")
        );
    }

    #[test]
    fn a_compact_chooser_says_why_the_worker_is_unavailable() {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.worker_error = Some("The Muxscope worker is not running".into());
        // Wide, the header says it; compact, the bottom line does.
        assert!(rendered(&mut app, 160, 44).contains("The Muxscope worker is not running"));
        let compact = rendered(&mut app, 60, 20);
        assert!(!compact.contains("MUXSCOPE"), "{compact}");
        assert!(
            compact.contains("The Muxscope worker is not running"),
            "{compact}"
        );
        app.worker_error = None;
        assert!(!rendered(&mut app, 60, 20).contains("worker"));
    }

    #[test]
    fn compact_visibility_small_heights_queries_errors_and_forced_modes() {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        for (width, height) in [(20, 6), (32, 12), (80, 40), (160, 12)] {
            let text = rendered(&mut app, width, height);
            assert!(text.contains("Sessions") && text.contains("History"));
            assert!(!text.contains("MUXSCOPE") && !text.contains("Preview"));
            assert!(app.tree_area.height > 0 && app.history_area.height > 0);
            assert!(!app.preview_visible(width, height));
        }
        app.mode = Mode::Search;
        app.query = "a long search with a visible ending".into();
        assert!(rendered(&mut app, 32, 24).contains("visible ending█"));
        app.mode = Mode::Normal;
        app.query.clear();
        app.error = "That pane has closed.".into();
        assert!(rendered(&mut app, 32, 24).contains("That pane has closed."));
        app.error.clear();
        app.config.history.enabled = false;
        rendered(&mut app, 40, 24);
        assert_eq!(app.tree_area.height, 23);
        assert_eq!(app.history_area, Rect::default());
        app.config.compact.mode = crate::config::CompactMode::Never;
        assert!(rendered(&mut app, 40, 24).contains("MUXSCOPE"));
        app.config.compact.mode = crate::config::CompactMode::Always;
        assert!(!rendered(&mut app, 160, 44).contains("MUXSCOPE"));
    }

    #[test]
    fn compact_help_wraps_and_scrolls_to_the_last_shortcut() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.mode = Mode::Help;
        assert!(rendered(&mut app, 32, 18).contains("Move down"));
        assert!(app.help_max_scroll > 16);
        app.help_scroll = u16::MAX;
        let text = rendered(&mut app, 32, 18);
        assert_eq!(app.help_scroll, app.help_max_scroll);
        assert!(text.contains("Esc returns."));
        app.help_scroll = 0;
        assert!(rendered(&mut app, 32, 18).contains("Move down"));
    }

    #[test]
    fn history_hints_preview_filtering_and_closed_targets() {
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        app.rebuild();
        let entries = vec![
            activity(&app.panes[0], State::Running, 3),
            activity(&app.panes[1], State::Input, 2),
            activity(&app.panes[2], State::Approval, 1),
        ];
        app.update_history(entries.clone());
        app.focus = Focus::History;
        assert!(!app.activate_hint(1));
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        assert_eq!(app.selected_target(), Some(app.panes[1].location()));
        assert_eq!(app.jump_hints().label(1), "0");
        let mut new_entries = entries;
        new_entries[0] = activity(&app.panes[0], State::Idle, 4);
        app.update_history(new_entries.clone());
        assert_eq!(app.history_selected, 1);
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        // Replacing the selected agent's event keeps its row and target.
        new_entries[1] = activity(&app.panes[1], State::Approval, 5);
        new_entries.swap(0, 1);
        app.update_history(new_entries);
        assert_eq!(app.history_selected, 1);
        assert_eq!(app.selected_history().unwrap().updated_ms, 5);
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        app.attention_only = true;
        app.rebuild();
        assert_eq!(app.history_rows.len(), 2);
        app.select_position(0);
        assert_eq!(app.selected_pane().unwrap().id, "%1");
        let selected = app.history_rows[app.history_selected];
        app.history[selected].exited = true;
        assert!(app.selected_pane().is_none());
        assert!(app.selected_target().is_none());
        app.panes.retain(|p| p.id != "%1");
        assert_eq!(app.selected_target(), None);
        app.config.confirm_jumps = false;
        assert!(app.activate_hint(0));
        app.query = "not present".into();
        app.rebuild();
        assert!(app.history_rows.is_empty());
    }

    #[test]
    fn history_order_stays_fixed_until_the_chooser_is_reopened() {
        let mut app = App::new(tree());
        app.panes = panes();
        app.focus = Focus::History;
        let first = activity(&app.panes[0], State::Running, 3);
        let mut second = activity(&app.panes[1], State::Input, 2);
        let third = activity(&app.panes[2], State::Running, 4);
        app.update_history(vec![first.clone(), second.clone()]);
        assert_eq!(app.selected_history().unwrap().pid, first.pid);
        second.state = State::Running;
        second.title = "Updated task".into();
        let incoming = vec![third.clone(), second.clone(), first.clone()];
        app.update_history(incoming.clone());
        assert_eq!(
            app.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![first.pid, second.pid, third.pid]
        );
        assert_eq!(app.selected_history().unwrap().pid, first.pid);
        assert_eq!(app.history[1].state, State::Running);
        assert_eq!(app.history[1].title, "Updated task");
        // Focus, search, and another turn must not reset the opening's order.
        app.focus = Focus::Tree;
        app.query = "Updated".into();
        app.rebuild_history();
        second.state = State::Input;
        app.update_history(vec![second, third, first]);
        app.query.clear();
        app.rebuild_history();
        assert_eq!(
            app.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![100, 101, 102]
        );
        let mut reopened = App::new(tree());
        reopened.update_history(incoming);
        assert_eq!(
            reopened.history.iter().map(|e| e.pid).collect::<Vec<_>>(),
            vec![102, 101, 100]
        );
    }

    #[test]
    fn history_targets_the_recorded_session_for_linked_panes() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = tracked_panes();
        let entry = activity(&app.panes[0], State::Input, 1);
        let mut linked = app.panes[0].clone();
        linked.session = "$9".into();
        app.panes.insert(0, linked);
        app.update_history(vec![entry]);
        app.focus = Focus::History;
        assert_eq!(app.selected_target(), Some(app.panes[1].location()));
        app.panes.retain(|p| p.session != "$1");
        assert!(app.selected_target().is_none());
    }

    #[test]
    fn history_layout_is_optional_and_uses_the_lower_half() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new(Config {
            view: View::All,
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.update_history(vec![activity(&app.panes[0], State::Input, 1)]);
        let mut terminal = Terminal::new(TestBackend::new(160, 44)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        assert!(app.history_area.y > app.tree_area.y);
        assert_eq!(app.history_area.x, app.tree_area.x);
        assert!(app.preview_area.x > app.history_area.x);
        assert!(app.tree_area.height.abs_diff(app.history_area.height) <= 1);
        app.config.history.enabled = false;
        terminal.draw(|f| app.draw(f)).unwrap();
        assert_eq!(app.history_area, Rect::default());
        app.config.history.enabled = true;
        app.config.compact.mode = crate::config::CompactMode::Never;
        app.focus = Focus::History;
        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        assert!(app.history_area.height > 0);
        assert_eq!(app.tree_area.height, 0);
    }

    #[test]
    fn relative_hint_labels_map_back_to_each_visible_row() {
        for count in [0_usize, 1, 14, 40, 400] {
            for origin in [0, count / 2, count.saturating_sub(1)] {
                let hints = JumpHints {
                    offset: 7,
                    count,
                    origin,
                    labels: (0..count).map(|i| hint(i, count)).collect(),
                };
                assert_eq!(hints.row(count), None);
                assert_eq!(hints.label(6), "");
                assert_eq!(hints.label(7 + count), "");
                for index in 0..count {
                    let row = hints.row(index).unwrap();
                    assert_eq!(hints.label(row), hint(index, count));
                }
            }
        }
    }

    #[test]
    fn relative_hints_restart_after_selection_and_freeze_during_entry() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.height = 6;
        assert!(!app.activate_hint(3));
        assert_eq!(app.selected, 3);
        assert_eq!(app.jump_hints().label(3), "0");
        assert_eq!(app.jump_hints().label(4), "1");
        assert_eq!(app.jump_hints().label(0), "3");
        app.activate_hint(1);
        assert_eq!(app.selected, 4);
        app.activate_hint(1);
        assert_eq!(app.selected, 5);
        app.activate_hint(1);
        assert_eq!(app.selected, 0);

        app.selected = 1;
        app.begin_jump(String::new());
        // A viewport resize must not change the targets of an unfinished hint.
        app.height = 2;
        app.offset = 2;
        assert_eq!(app.jump_hints().label(2), "1");
        assert_eq!(app.jump_hints().row(1), Some(2));
        app.activate_hint(1);
        assert_eq!(app.selected, 2);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(app.jump_hints().count, 2);
        assert_eq!(app.jump_hints().label(2), "0");
    }

    #[test]
    fn project_navigation_skips_children_wraps_and_respects_filters() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            sort: Sort::Name,
            ..tree()
        });
        app.panes = panes();
        for (i, name) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
            app.panes[i].session = format!("${i}");
            app.panes[i].session_name = name.into();
            app.panes[i].window = format!("@{i}");
        }
        app.rebuild();
        app.height = 2;
        app.selected = 2; // A pane inside alpha.
        app.move_project(1);
        assert_eq!(app.selected, 3);
        assert_eq!(app.rows[app.selected].label, "beta");
        assert!((app.offset..app.offset + app.height).contains(&app.selected));

        app.selected = 5; // A pane inside beta; reverse skips beta's own header.
        app.move_project(-1);
        assert_eq!(app.selected, 0);
        app.move_project(-1);
        assert_eq!(app.rows[app.selected].label, "gamma");
        app.move_project(1);
        assert_eq!(app.selected, 0);

        app.query = "beta".into();
        app.rebuild();
        app.selected = 2;
        app.move_project(1);
        assert_eq!(app.selected, 0);
        assert_eq!(app.rows[app.selected].label, "beta");
        app.move_project(-1);
        assert_eq!(app.selected, 0);

        app.query.clear();
        app.all_branches(false);
        app.selected = 0;
        app.move_project(1);
        assert_eq!(app.rows[app.selected].label, "beta");

        app.query = "no matching project".into();
        app.rebuild();
        app.move_project(1);
        app.move_project(-1);
        assert!(app.rows.is_empty());
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn hints_select_with_confirmation_and_open_only_when_disabled() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            relative_jumps: false,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.height = 2;
        app.offset = 2;
        app.begin_jump("a".into());
        assert!(!app.activate_hint(1));
        assert_eq!(app.selected, 3);
        assert!(matches!(app.mode, Mode::Normal));
        assert_eq!(
            app.rows[app.selected].target(&app.panes),
            Some(app.panes[1].location())
        );

        // A digit outside the viewport cannot select an offscreen row.
        assert!(!app.activate_hint(2));
        assert_eq!(app.selected, 3);

        app.config.confirm_jumps = false;
        assert!(app.activate_hint(0));
        assert_eq!(app.selected_target(), Some(app.panes[0].location()));
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn jump_hints_skip_commands_and_stay_unique_on_tall_terminals() {
        assert_eq!(hint(10, 44), "aa");
        assert_eq!(hint(17, 44), "ah");
        assert_eq!(hint(36, 44), "ia");
        for height in [44, 400, 1000] {
            let labels: Vec<_> = (0..height).map(|i| hint(i, height)).collect();
            assert_eq!(labels.iter().collect::<HashSet<_>>().len(), height);
            for label in &labels[10..] {
                assert!(!"bcdfghjklqrtvx".contains(label.chars().next().unwrap()));
                assert_eq!(label.len(), labels[10].len());
            }
        }
    }

    #[test]
    fn default_view_shows_agent_tabs_and_allows_expanding_panes() {
        let mut app = App::new(tree());
        app.panes = panes();
        app.panes[0].agents.push(crate::codex::Agent {
            question_pending: false,
            provider: Provider::Codex,
            title: "Build the dashboard".into(),
            pid: 42,
            session_id: "thread".into(),
            state: State::Input,
            detail: String::new(),
            updated_ms: 0,
            source: "hook".into(),
            cwd: String::new(),
        });
        app.rebuild();
        assert_eq!(app.rows.len(), 2);
        assert!(app.rows.iter().all(|r| r.kind != Kind::Pane));
        app.move_by(1);
        assert!(app.rows[app.selected].kind == Kind::Window);
        app.branch(true);
        assert_eq!(app.rows.len(), 3);
        assert!(app.rows[2].kind == Kind::Pane);
    }

    #[test]
    fn session_shows_each_status_in_tab_pane_and_process_order() {
        let mut app = App::new(Config {
            icons: crate::config::Icons::Text,
            ..tree()
        });
        app.panes = panes();
        for (pane, pid, provider, state) in [
            (0, 30, "omp", State::Input),
            (0, 20, "codex", State::Running),
            (1, 40, "codex", State::Input),
            (2, 50, "omp", State::Input),
        ] {
            app.panes[pane].agents.push(crate::codex::Agent {
                question_pending: false,
                provider: Provider::parse(provider).unwrap(),
                title: "Task".into(),
                pid,
                session_id: pid.to_string(),
                state,
                detail: String::new(),
                updated_ms: 0,
                source: "hook".into(),
                cwd: String::new(),
            });
        }
        app.panes.reverse();
        app.rebuild();
        let line = summary(
            &app.rows[0],
            &app.panes,
            &app.unplaced,
            &app.teams.machines,
            &app.icons,
            &app.large_icons,
        );
        assert_eq!(line.to_string(), "▶ ? ? ? ");
        assert_eq!(line.spans[0].style.fg, Some(GREEN));
        assert!(
            line.spans[1..]
                .iter()
                .all(|span| span.style.fg == Some(YELLOW))
        );
        // Tabs still identify their agents beside the title.
        assert!(
            summary(
                &app.rows[1],
                &app.panes,
                &app.unplaced,
                &app.teams.machines,
                &app.icons,
                &app.large_icons
            )
            .to_string()
            .contains("Codex")
        );
    }

    #[test]
    fn expanded_tree_includes_every_session_window_and_pane() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        assert_eq!(app.rows.len(), 6);
        assert_eq!(
            app.rows[3].target(&app.panes),
            Some(app.panes[1].location())
        );
        app.all_branches(false);
        assert_eq!(app.rows.len(), 1);
        app.branch(true);
        assert_eq!(app.rows.len(), 3);
    }
    #[test]
    fn finished_one_time_schedules_fold_under_a_browsable_group() {
        let mut app = App::new(tree());
        let record = |id: &str, cron: Option<&str>, at: Option<&str>, claimed: bool| {
            crate::scheduling::Record {
                schedule: crate::scheduling::Schedule {
                    id: id.into(),
                    cron: cron.map(Into::into),
                    at: at.map(Into::into),
                    timezone: None,
                    enabled: !claimed,
                    provider: "claude".into(),
                    session_id: None,
                    session_file: None,
                    reuse: false,
                    cwd: "/tmp".into(),
                    tmux_session: "master".into(),
                    prompt: "prompt".into(),
                    hub: None,
                    source: None,
                },
                created_minute: 0,
                last_claimed_minute: None,
                last_claimed_at: claimed.then(|| at.unwrap().into()),
                last_outcome: None,
                recovery_needed: false,
                conversation: None,
            }
        };
        app.schedules = vec![
            record("daily", Some("0 9 * * *"), None, false),
            record("done", None, Some("2020-01-01T00:00:00Z"), true),
            record("later", None, Some("2999-01-01T00:00:00Z"), false),
        ];
        app.rebuild();
        let keys = |app: &App| app.rows.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
        let group = format!("{}{PAST_SCHEDULES}", keys(&app)[0]);
        assert_eq!(
            keys(&app)[1..],
            ["cron:daily", "cron:later", group.as_str()]
        );
        assert_eq!(app.rows[3].label, "Past schedules (1)");
        // A new agent from a schedule, or the group of past ones, starts in
        // the schedule's project and folder.
        for selected in [1, 3] {
            app.selected = selected;
            assert_eq!(
                app.launch_place(),
                Some(("master".to_owned(), "/tmp".to_owned()))
            );
        }

        app.selected = 3;
        app.branch(true);
        assert_eq!(keys(&app)[4], "cron:done");
        assert_eq!(app.rows[4].parent.as_deref(), Some(group.as_str()));
        app.selected = 4;
        app.branch(false);
        assert_eq!(app.selected, 3);
        assert_eq!(app.rows.len(), 4);
        app.branch(true);
        assert_eq!(app.rows.len(), 5);
        app.branch(false);
        assert_eq!(app.rows.len(), 4);

        app.query = "done".into();
        app.rebuild();
        assert_eq!(keys(&app)[1..], [group.as_str(), "cron:done"]);
    }
    #[test]
    fn searching_opens_ancestors_and_keeps_the_matching_pane() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Sessions,
            ..tree()
        });
        app.panes = panes();
        app.query = "%1".into();
        app.rebuild();
        assert_eq!(app.rows.len(), 3);
        assert_eq!(
            app.rows[2].target(&app.panes),
            Some(app.panes[1].location())
        );
    }
    #[test]
    fn native_agents_are_individually_selectable_with_default_tab_expansion() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Tabs,
            ..tree()
        });
        let mut agents = panes();
        for (index, pane) in agents.iter_mut().enumerate() {
            pane.managed_project = Some("project".into());
            pane.window = "@20".into();
            pane.window_name = "Agents".into();
            pane.window_index = 0;
            pane.index = index as u32;
        }
        app.panes = agents;
        app.rebuild();
        for pane in &app.panes {
            assert!(app.rows.iter().any(|row| {
                row.kind == Kind::Pane && row.target(&app.panes) == Some(pane.location())
            }));
        }
        let session = app
            .rows
            .iter()
            .find(|row| row.kind == Kind::Session)
            .unwrap();
        assert_eq!(
            session.target(&app.panes),
            Some(TerminalRef::new("test,1".into(), "$1".into()))
        );
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Window)
            .unwrap();
        let window = app.rows[app.selected].key.clone();
        assert!(app.is_expanded(&window));
        app.branch(false);
        assert!(!app.is_expanded(&window));
        assert!(
            !app.rows
                .iter()
                .any(|row| row.parent.as_ref() == Some(&window))
        );
        app.branch(true);
        assert!(app.is_expanded(&window));
        assert!(
            app.rows
                .iter()
                .any(|row| row.kind == Kind::Pane && row.parent.as_ref() == Some(&window))
        );
    }

    #[test]
    fn origin_selects_the_most_specific_visible_row_of_its_exact_pane() {
        for (expand, kind) in [
            (Expand::Sessions, Kind::Session),
            (Expand::Tabs, Kind::Window),
            (Expand::Panes, Kind::Pane),
        ] {
            let mut app = App::new(Config {
                view: View::All,
                expand,
                ..tree()
            });
            app.panes = panes();
            app.rebuild();
            let row = &app.rows[app.origin_row("$1", "%1").unwrap()];
            assert!(row.kind == kind);
            assert!(row.members.contains(&1));
            if kind == Kind::Pane {
                assert_eq!(row.target(&app.panes), Some(app.panes[1].location()));
            }
            assert_eq!(app.origin_row("$2", "%1"), None);
            assert_eq!(app.origin_row("$1", "%9"), None);
        }
    }

    #[test]
    fn originating_project_without_agents_keeps_a_selectable_header() {
        let mut app = App::new(tree());
        assert_ne!(app.config.view, View::All);
        app.panes = panes();
        app.rebuild();
        assert!(app.rows.is_empty());
        app.origin_project = Some("project".into());
        app.rebuild();
        assert_eq!(app.rows.len(), 1);
        assert!(app.rows[0].kind == Kind::Session && app.rows[0].label == "project");
        assert_eq!(app.rows[0].pane, Some(0));
        app.query = "elsewhere".into();
        app.rebuild();
        assert!(app.rows.is_empty());
    }

    #[test]
    fn agents_outside_tmux_join_their_project_and_never_target_a_pane() {
        let mut app = App::new(tree());
        app.panes = tracked_panes();
        let dir = crate::test_support::tempdir().unwrap();
        let cwd = dir.path().join("project");
        std::fs::create_dir_all(cwd.join(".git")).unwrap();
        let other = dir.path().join("elsewhere");
        std::fs::create_dir(&other).unwrap();
        let agent = |pid, cwd: &std::path::Path, state| crate::codex::Agent {
            provider: Provider::Claude,
            title: format!("Plain terminal {pid}"),
            pid,
            session_id: String::new(),
            state,
            question_pending: false,
            detail: "Ready".into(),
            updated_ms: 0,
            source: "hook".into(),
            cwd: cwd.to_string_lossy().into_owned(),
        };
        app.unplaced = vec![
            Discovered::outside_tmux(agent(901, &cwd, State::Input)),
            Discovered::outside_tmux(agent(902, &other, State::Running)),
        ];
        app.rebuild();
        let project = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == "project")
            .unwrap();
        // The tmux session of the same name gains the agent beside its panes.
        assert!(app.rows[project].pane.is_some());
        assert_eq!(app.rows[project].agents, vec![0]);
        let child = app
            .rows
            .iter()
            .position(|row| row.hostless() == Some(0))
            .unwrap();
        assert_eq!(
            app.rows[child].parent.as_deref(),
            Some(app.rows[project].key.as_str())
        );
        assert_eq!(app.rows[child].label, "Plain terminal 901");
        assert_eq!(app.rows[child].target(&app.panes), None);
        assert_eq!(app.rows[child].rename_target(&app.panes), None);
        assert!(
            summary(
                &app.rows[child],
                &app.panes,
                &app.unplaced,
                &app.teams.machines,
                &app.icons,
                &[None, None]
            )
            .to_string()
            .contains(app.icons.state(State::Input))
        );
        // A project with no tmux session gets a header of its own.
        let elsewhere = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == "elsewhere")
            .unwrap();
        assert_eq!(app.rows[elsewhere].pane, None);
        assert_eq!(app.rows[elsewhere].agents, vec![1]);
        app.selected = child;
        assert_eq!(
            app.selected_hostless().map(|found| found.agent.pid),
            Some(901)
        );
        assert!(app.selected_pane().is_none());
        let screen = rendered(&mut app, 160, 30);
        assert!(screen.contains("Runs outside tmux"), "{screen}");
        app.query = "elsewhere".into();
        app.rebuild();
        assert!(app.rows.iter().all(|row| row.hostless() != Some(0)));
        assert!(app.rows.iter().any(|row| row.hostless() == Some(1)));
    }

    /// A machine agent as the worker lists it: pid 0, no host pane, and its
    /// wrapped keys, with `machine`.
    fn machine_value(inner_pid: u32, state: &str, machine_state: &str) -> serde_json::Value {
        let inner = muxscope_protocol::process_key("boot", "claude", inner_pid, "1");
        serde_json::json!({
            "id": format!("a{inner_pid}"), "provider": "claude",
            "title": format!("Machine task {inner_pid}"), "pid": 0, "session_id": "s",
            "state": state, "question_pending": false, "detail": "", "updated_ms": 1,
            "source": "hook", "cwd": "/home/me/.local/state/muxscope/machines/project/repo",
            "project": "project", "pane": "", "window": "", "tmux_session_id": "",
            "sessions": [],
            "process_key": muxscope_protocol::machine_key("project", &inner).unwrap(),
            "conversation_key": muxscope_protocol::machine_key(
                "project",
                &format!("{inner}-conversation"),
            ),
            "machine": {"name": "project", "state": machine_state, "pid": inner_pid,
                        "pane": "%3", "window": "@1", "session": "$0", "host_pane": "%41"},
        })
    }

    /// `value`, a machine entry, as another person's worker lists it to this
    /// one: its keys wrapped with their name, and `shared`.
    fn received_value(
        mut value: serde_json::Value,
        role: &str,
        kind: &str,
        state: &str,
    ) -> serde_json::Value {
        let wrap = |key: &serde_json::Value| {
            muxscope_protocol::peer_key("georgi", key.as_str().unwrap()).unwrap()
        };
        let session = format!("s{}", value["machine"]["pid"]);
        let inner: serde_json::Value = muxscope_protocol::machine_key(
            "project",
            &muxscope_protocol::serialized_key("conversation", &["claude", &session]),
        )
        .into();
        value["process_key"] = wrap(&value["process_key"]).into();
        value["conversation_key"] = wrap(&inner).into();
        value["shared"] = serde_json::json!({"by": "Georgi", "person": "georgi",
            "role": role, "kind": kind, "key": inner, "state": state});
        // As the worker lists it: no path of the sharer's.
        value.as_object_mut().unwrap().remove("cwd");
        value
    }

    #[test]
    fn shared_agents_list_apart_and_refuse_what_their_role_lacks() {
        let mut app = App::new(tree());
        let mut panes = tracked_panes();
        // This person's own machine project of the same name, shared with Ana.
        let mut own = machine_value(170, "running", "running");
        own["shares"] = serde_json::json!([{"id": "s-1", "person": "ana", "name": "Ana",
            "role": "viewer", "kind": "project"}]);
        let mut listed = vec![
            own,
            received_value(
                machine_value(171, "running", "running"),
                "viewer",
                "project",
                "linked",
            ),
        ];
        let mut machines = crate::machines_ui::assign(&mut listed);
        let mut ended = machine_value(160, "idle", "running");
        ended["id"] = "history-1".into();
        ended["exited"] = true.into();
        ended["tab"] = "0: Agents".into();
        for field in ["boot", "server", "tmux_session", "process_start"] {
            ended[field] = "".into();
        }
        let mut recorded = vec![received_value(ended, "viewer", "project", "linked")];
        machines.extend(crate::machines_ui::assign(&mut recorded));
        app.unplaced = place_agents(&mut panes, &listed);
        app.panes = panes;
        app.teams = Teams::listed(&listed, &recorded);
        app.teams.machines = machines;
        let mut entry: crate::history::Entry = serde_json::from_value(recorded[0].clone()).unwrap();
        entry.exited = true;
        app.update_history(vec![entry]);
        app.rebuild();

        let row_of = |app: &App, label: &str| {
            app.rows
                .iter()
                .position(|row| row.kind == Kind::Session && row.label == label)
                .unwrap()
        };
        // The received agent is under its own project row, never this person's.
        let own_project = row_of(&app, "project");
        let received = row_of(&app, "project ⇄ Georgi");
        assert_eq!(app.rows[own_project].agents, vec![0]);
        assert_eq!(app.rows[received].agents, vec![1]);
        let badge = |app: &App, row: usize| {
            summary(
                &app.rows[row],
                &app.panes,
                &app.unplaced,
                &app.teams.machines,
                &app.icons,
                &[None, None],
            )
            .to_string()
        };
        let (received_glyph, given_glyph) =
            (app.icons.get(Icon::Received), app.icons.get(Icon::Given));
        let agent_row = |app: &App, index: usize| {
            app.rows
                .iter()
                .position(|row| row.hostless() == Some(index))
                .unwrap()
        };
        let mine = badge(&app, agent_row(&app, 0));
        assert!(mine.contains(&format!("{given_glyph}1")), "{mine}");
        assert!(!mine.contains(received_glyph), "{mine}");
        let theirs = badge(&app, agent_row(&app, 1));
        assert!(theirs.contains(received_glyph), "{theirs}");
        let screen = rendered(&mut app, 160, 30);
        assert!(screen.contains("project ⇄ Georgi"), "{screen}");
        assert!(screen.contains("viewer"), "{screen}");

        // The preview names the sharer and the role.
        app.selected = agent_row(&app, 1);
        let screen = rendered(&mut app, 160, 30);
        assert!(screen.contains("shared by Georgi · viewer"), "{screen}");
        assert!(
            process_label(app.unplaced[1].agent.pid, listed[1]["process_key"].as_str())
                .contains("georgi's machine project")
        );

        // A viewer: what a share never allows, and what the role lacks, say why.
        for action in [
            Action::Close,
            Action::Stop,
            Action::Rename,
            Action::Keep,
            Action::Absorb,
            Action::TeamChoice,
            Action::Schedule,
            Action::NewAgent,
            Action::Confirm,
        ] {
            let refusal = app.share_refusal(action);
            assert!(
                refusal
                    .as_deref()
                    .is_some_and(|text| text.contains("Georgi")),
                "{action:?}: {refusal:?}"
            );
        }
        assert_eq!(app.share_refusal(Action::Mute), None);
        assert!(
            app.share_refusal(Action::NewAgent)
                .unwrap()
                .contains("viewer")
        );
        // This person's own agent is unaffected.
        app.selected = agent_row(&app, 0);
        assert_eq!(app.share_refusal(Action::Close), None);
        // Tagged received agents count for the tagged actions.
        app.tags.insert(app.rows[agent_row(&app, 1)].key.clone());
        assert!(app.share_refusal(Action::Stop).is_some());
        app.tags.clear();

        // A viewer cannot resume; a collaborator can, and starts agents only
        // with a project share.
        app.focus = Focus::History;
        app.history_selected = 0;
        assert!(
            app.share_refusal(Action::Confirm)
                .unwrap()
                .contains("cannot resume")
        );
        for machine in app.teams.machines.values_mut() {
            if let Some(shared) = machine.shared.as_mut() {
                shared.role = muxscope_protocol::ShareRole::Collaborator;
                shared.kind = muxscope_protocol::ShareKind::Chat;
            }
        }
        assert_eq!(app.share_refusal(Action::Confirm), None);
        assert!(app.share_refusal(Action::Close).is_some());
        app.focus = Focus::Tree;
        app.selected = agent_row(&app, 1);
        assert!(
            app.share_refusal(Action::NewAgent)
                .unwrap()
                .contains("Only a project share")
        );
        for machine in app.teams.machines.values_mut() {
            if let Some(shared) = machine.shared.as_mut() {
                shared.kind = muxscope_protocol::ShareKind::Project;
            }
        }
        assert_eq!(app.share_refusal(Action::NewAgent), None);
        // The live agent opens only in the apps, and the project has no session here.
        assert!(
            app.share_refusal(Action::Confirm)
                .unwrap()
                .contains("run on their computer")
        );
        app.selected = received;
        assert!(
            app.share_refusal(Action::Confirm)
                .unwrap()
                .contains("no session here")
        );

        // A share refusal from the worker shows its sentence.
        app.error = "worker error: share_role: a viewer cannot send_message".into();
        let screen = rendered(&mut app, 160, 30);
        assert!(
            screen.contains("Your role on this share does not allow that."),
            "{screen}"
        );
    }

    #[test]
    fn machine_agents_join_their_project_apart_from_every_host_pane() {
        let mut app = App::new(tree());
        let mut panes = tracked_panes();
        let host_agents: Vec<usize> = panes.iter().map(|pane| pane.agents.len()).collect();
        // Both machine agents have pid 0 and no pane; a host pane with an empty
        // ID or PID 0 must not take them.
        panes[0].id.clear();
        let mut listed = vec![
            machine_value(170, "running", "running"),
            machine_value(171, "idle", "stopped"),
        ];
        let mut machines = crate::machines_ui::assign(&mut listed);
        let mut recorded = vec![serde_json::json!({
            "id": "history-1", "boot": "", "server": "", "pane": "", "tmux_session": "",
            "provider": "claude", "pid": 0, "process_start": "", "session_id": "old",
            // A stopped machine's entries, from the host's copy, have no detail.
            "state": "idle", "updated_ms": 1, "title": "Ended in machine",
            "project": "project", "tab": "0: Agents", "exited": true,
            "process_key": muxscope_protocol::machine_key(
                "project",
                &muxscope_protocol::process_key("boot", "claude", 160, "1"),
            ),
            "machine": {"name": "project", "state": "running", "pid": 160},
        })];
        machines.extend(crate::machines_ui::assign(&mut recorded));
        app.unplaced = place_agents(&mut panes, &listed);
        assert_eq!(
            panes
                .iter()
                .map(|pane| pane.agents.len())
                .collect::<Vec<_>>(),
            host_agents
        );
        app.panes = panes;
        app.teams = Teams::listed(&listed, &recorded);
        app.teams.machines = machines;
        let mut entry: crate::history::Entry = serde_json::from_value(recorded[0].clone()).unwrap();
        entry.exited = true;
        app.update_history(vec![entry]);
        app.rebuild();

        let project = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == "project")
            .unwrap();
        assert_eq!(app.rows[project].agents, vec![0, 1]);
        let rows: Vec<usize> = (0..2)
            .map(|index| {
                app.rows
                    .iter()
                    .position(|row| row.hostless() == Some(index))
                    .unwrap()
            })
            .collect();
        assert_ne!(app.rows[rows[0]].key, app.rows[rows[1]].key);
        for (index, &row) in rows.iter().enumerate() {
            assert_eq!(
                app.rows[row].parent.as_deref(),
                Some(app.rows[project].key.as_str())
            );
            assert_eq!(app.rows[row].target(&app.panes), None);
            app.selected = row;
            assert_eq!(
                app.selected_machine().map(|machine| &machine.process_key),
                listed[index]["process_key"]
                    .as_str()
                    .map(str::to_owned)
                    .as_ref()
            );
            // Each names its own conversation, not another machine agent's.
            assert_eq!(
                app.name_subject().map(|(key, _)| key),
                listed[index]["conversation_key"]
                    .as_str()
                    .map(str::to_owned)
            );
        }
        // The running one shows its state, the stopped one that it is stopped,
        // both with the machine badge, as does their project.
        let badge = |row: usize| {
            summary(
                &app.rows[row],
                &app.panes,
                &app.unplaced,
                &app.teams.machines,
                &app.icons,
                &[None, None],
            )
        };
        let machine = app.icons.get(Icon::Machine);
        let running = badge(rows[0]).to_string();
        assert!(running.contains(machine), "{running}");
        assert!(
            running.contains(app.icons.state(State::Running)),
            "{running}"
        );
        let stopped = badge(rows[1]);
        assert!(stopped.to_string().contains(app.icons.get(Icon::Stopped)));
        assert!(!stopped.to_string().contains(app.icons.state(State::Idle)));
        assert!(
            stopped
                .spans
                .iter()
                .any(|span| span.content.contains(app.icons.get(Icon::Stopped))
                    && span.style.fg == Some(MUTED))
        );
        assert!(badge(project).to_string().contains(machine));
        assert!(app.row_has_machine(&app.rows[project]));

        // The ended conversation is in the history, never at a host tab.
        assert!(app.rows.iter().all(|row| row.archive.is_none()));
        assert!(archive_location(&app.history[0], &app.panes, &app.server).is_none());
        assert_eq!(
            app.conversation(&app.history[0]),
            app.teams.machines[&app.history[0].pid].conversation_key
        );

        // Gone from the listing, its entry is exited before the machine's history says so.
        let exited: Vec<bool> = machine_entries_exited(&recorded, &listed)
            .map(|(_, exited)| exited)
            .collect();
        assert_eq!(exited, [true]);
        let mut still = recorded.clone();
        still[0]["exited"] = false.into();
        still[0]["process_key"] = listed[0]["process_key"].clone();
        let exited: Vec<bool> = machine_entries_exited(&still, &listed)
            .map(|(_, e)| e)
            .collect();
        assert_eq!(exited, [false]);
        still[0]["machine"] = serde_json::Value::Null;
        still[0]["process_key"] = "muxscope:process:v1/elsewhere".into();
        let exited: Vec<bool> = machine_entries_exited(&still, &listed)
            .map(|(_, e)| e)
            .collect();
        assert_eq!(
            exited,
            [false],
            "a host entry is the worker's to call exited"
        );

        // A live machine agent's history entry names its machine as its server,
        // and is still the live agent, never an exited one.
        let mut live = app.history[0].clone();
        live.exited = false;
        live.pid = app.unplaced[0].agent.pid;
        live.server = "muxscope-machine:project".into();
        let label = app.history_label(&live, false);
        assert!(
            !label.contains("(exited)") && label.contains("Machine task 170"),
            "{label}"
        );

        // The preview names the machine; typing in it is not offered.
        app.selected = rows[0];
        let screen = rendered(&mut app, 160, 30);
        assert!(screen.contains("machine project"), "{screen}");
        assert!(!screen.contains("Runs outside tmux"), "{screen}");
        assert!(machine_typing(&app.config.keys).contains("not in machines yet"));
        assert_eq!(
            process_label(app.unplaced[0].agent.pid, listed[0]["process_key"].as_str()),
            "in machine project"
        );
        assert_eq!(process_label(4242, None), "PID 4242");

        // A refusal shows its sentence, not its code.
        app.error = "machine_stopped: The machine project is stopped.".into();
        let screen = rendered(&mut app, 160, 30);
        assert!(
            screen.contains("The machine project is stopped."),
            "{screen}"
        );
        assert!(!screen.contains("machine_stopped"), "{screen}");

        // A new session never starts in a machine conversation's folder.
        app.history[0].cwd = "/srv/project".into();
        app.focus = Focus::History;
        app.history_selected = app
            .history_rows
            .iter()
            .position(|&index| index == 0)
            .unwrap();
        assert_eq!(
            app.selected_entry().map(|entry| entry.pid),
            Some(app.history[0].pid)
        );
        assert_eq!(app.session_cwd(), None);

        // Deleting it goes only as the worker's plan, which deletes it in the machine.
        let deletion = Deletion::new(
            &app.server,
            Vec::new(),
            &app.panes,
            vec![app.history[0].clone()],
        )
        .unwrap();
        let refused = deletion_request(&deletion, None).unwrap_err().to_string();
        assert!(refused.contains("inside its machine"), "{refused}");
        // The worker's plan, as it answers plan_history_deletion for a machine's.
        let planned = serde_json::json!({
            "plan": {"machine": "project", "inner": {"entries": [], "opaque": 1},
                     "host": serde_json::to_value(&deletion).unwrap()},
            "topics": [], "conversation_key": "k",
        });
        let (shown, plan) = machine_deletion(&planned, &app.history[0]).unwrap();
        assert_eq!(shown.entries[0].0.pid, app.history[0].pid);
        assert_eq!(
            plan, planned["plan"],
            "the plan goes back exactly as planned"
        );
        assert!(
            machine_deletion(
                &serde_json::json!({"plan": {"machine": "project"}}),
                &app.history[0]
            )
            .is_err()
        );
        let (method, arguments) = deletion_request(&shown, Some(&plan)).unwrap();
        assert_eq!((method, &arguments["plan"]), ("delete_history", &plan));
    }

    #[test]
    fn a_machine_conversation_resumes_into_its_attach_pane_never_the_receipts_place() {
        let receipt = serde_json::json!({
            "machine": {"name": "project", "state": "running"},
            "process_key": "muxscope:machine:v1/7:project/5:inner",
            "server_key": "inside,9", "target": "$9:@9.%9", "pane": "%9",
        });
        let mut asked = None;
        let opened = restored(&receipt, |key| {
            asked = Some(key.to_owned());
            Ok(TerminalRef::new("host,1".into(), "$1:@2.%3".into()))
        })
        .unwrap();
        assert_eq!(
            asked.as_deref(),
            Some("muxscope:machine:v1/7:project/5:inner")
        );
        assert_eq!(
            (opened.server.as_str(), opened.target.as_str()),
            ("host,1", "$1:@2.%3")
        );
        let host = restored(
            &serde_json::json!({"server_key": "host,1", "target": "$1:@1.%1"}),
            |_| panic!("a host conversation never opens through a machine"),
        )
        .unwrap();
        assert_eq!(host.target, "$1:@1.%1");

        // Resumed but not listed yet: the host attach pane its receipt names.
        let unlisted = serde_json::json!({
            "machine": {"name": "project", "target": "$9:@9.%9"},
            "process_key": null, "server_key": "host,1", "target": "$1:@2.%41",
        });
        let opened = restored(&unlisted, |_| panic!("no key to focus")).unwrap();
        assert_eq!(opened.target, "$1:@2.%41");
        let detached = serde_json::json!({
            "machine": {"name": "project"}, "process_key": null,
            "server_key": "", "target": "",
        });
        assert!(restored(&detached, |_| panic!("no key to focus")).is_err());
    }

    #[test]
    fn a_new_session_never_starts_in_a_machines_folder() {
        let mut app = App::new(tree());
        let mut panes = tracked_panes();
        let state = muxscope_protocol::state_directory();
        panes[0].cwd = state
            .join("machines/project/project")
            .to_string_lossy()
            .into_owned();
        app.panes = panes;
        app.rebuild();
        app.selected = app.rows.iter().position(|row| row.pane == Some(0)).unwrap();
        assert!(
            app.selected_pane()
                .is_some_and(|pane| pane.cwd.contains("/machines/"))
        );
        assert_eq!(app.session_cwd(), None);
        app.panes[0].cwd = "/srv/project".into();
        assert_eq!(app.session_cwd().as_deref(), Some("/srv/project"));
    }

    #[test]
    fn single_native_agent_is_targeted_by_its_collapsed_tab() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Tabs,
            ..tree()
        });
        let mut agent = panes().remove(0);
        agent.managed_project = Some("project".into());
        agent.window = "@20".into();
        agent.window_name = "Agents".into();
        agent.window_index = 0;
        app.panes = vec![agent];
        app.rebuild();
        assert!(!app.rows.iter().any(|row| row.kind == Kind::Pane));
        let window = app
            .rows
            .iter()
            .find(|row| row.kind == Kind::Window)
            .unwrap();
        assert!(!app.is_expanded(&window.key));
        assert_eq!(window.target(&app.panes), Some(app.panes[0].location()));
        let mut second = app.panes[0].clone();
        second.id = "%21".into();
        second.index = 1;
        app.panes.push(second);
        app.rebuild();
        assert_eq!(
            app.rows.iter().filter(|row| row.kind == Kind::Pane).count(),
            2
        );
        app.panes.pop();
        app.rebuild();
        assert!(!app.rows.iter().any(|row| row.kind == Kind::Pane));
    }

    #[test]
    fn managed_projects_group_with_manual_panes_without_broad_targets() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        let mut managed = app.panes[0].clone();
        managed.session_name = "project".into();
        managed.managed_project = Some("project".into());
        managed.window = "@20".into();
        managed.id = "%20".into();
        app.panes.push(managed.clone());
        managed.managed_project = Some("other".into());
        managed.session = "$9".into();
        managed.session_name = "other".into();
        managed.window = "@21".into();
        managed.id = "%21".into();
        app.panes.push(managed);
        app.rebuild();
        let projects: Vec<_> = app
            .rows
            .iter()
            .filter(|row| row.kind == Kind::Session)
            .collect();
        assert_eq!(
            projects
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            vec!["other", "project"]
        );
        let project = projects.iter().find(|row| row.label == "project").unwrap();
        assert_eq!(
            project.members.iter().copied().collect::<HashSet<_>>(),
            HashSet::from([0, 1, 2, 3])
        );
        assert_eq!(
            project.target(&app.panes),
            Some(TerminalRef::new("test,1".into(), "$1".into()))
        );
        assert_eq!(
            project.rename_target(&app.panes),
            project.target(&app.panes)
        );
        assert_eq!(
            projects[0].target(&app.panes),
            Some(TerminalRef::new("test,1".into(), "$9".into()))
        );
        assert!(
            app.rows.iter().any(|row| row.kind == Kind::Pane
                && row.target(&app.panes) == Some(app.panes[3].location()))
        );
        app.selected = app
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == "project")
            .unwrap();
        app.kill_mode(false);
        let Mode::Kill { deletion, .. } = &app.mode else {
            panic!("missing confirmation")
        };
        assert!(deletion.targets.iter().all(|(kind, _)| *kind == Kind::Pane));
        assert!(Deletion::contains(&deletion.targets, &app.panes[3]));
        assert!(!Deletion::contains(&deletion.targets, &app.panes[4]));
    }

    #[test]
    fn selection_survives_refresh_and_linked_windows_are_unique() {
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        app.selected = 3;
        let selected = app.rows[3].key.clone();
        app.panes.reverse();
        app.rebuild();
        assert_eq!(app.rows[app.selected].key, selected);
        let mut linked = app.panes[0].clone();
        linked.session = "$2".into();
        linked.session_name = "linked".into();
        app.panes.push(linked);
        app.rebuild();
        let keys: HashSet<_> = app.rows.iter().map(|r| &r.key).collect();
        assert_eq!(keys.len(), app.rows.len());
    }
    #[test]
    fn render_handles_small_and_wide_terminals() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut app = App::new(Config {
            view: View::All,
            expand: Expand::Panes,
            ..tree()
        });
        app.panes = panes();
        app.rebuild();
        for (w, h) in [(20, 5), (80, 24), (160, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| app.draw(f)).unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert_eq!(text.contains("Preview"), w >= 120);
        }
    }
}
