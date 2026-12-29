//! Team hierarchies, project records/checkouts, project files, and mark (mute/keep) state.
use super::lifecycle::Folded as _;
use super::{App, ENDED_ROW, Focus, Row, Shown, View, clean, order, row_agents};
use crate::dialog::{MUTED, RED, YELLOW};
use crate::keys::Action;
use crate::project_file_ui::FileShown as _;
use ratatui::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use vendetta_protocol::State;
use vendetta_protocol::deletion::Kind;
use vendetta_protocol::rpc::projects::{CheckoutRef, HOST, ListedProject};
use vendetta_ui_common::icons::Icon;
use vendetta_ui_common::team;

/// A listed agent's or entry's project id and checkout.
pub(super) type Located = (String, Option<CheckoutRef>);

/// Who manages whom, as the worker lists its agents and their history.
#[derive(Clone, Debug, Default)]
pub(in crate::ui) struct Teams {
    /// Each live agent's conversation, by provider and PID.
    pub(super) live: HashMap<(String, u32), String>,
    /// Each live agent's `(provider, pid)`, by its `process_key`.
    pub(super) processes: HashMap<String, (String, u32)>,
    /// Conversations that manage a team.
    pub(super) managers: HashSet<String>,
    /// Each member's managers, oldest first, by conversation.
    pub(super) managed_by: HashMap<String, Vec<String>>,
    /// Each listed conversation's name: its title, else its provider.
    pub(super) names: HashMap<String, String>,
    /// Conversations the owner or their manager muted.
    pub(super) muted: HashSet<String>,
    /// Conversations the owner keeps from auto-delete.
    pub(super) kept: HashSet<String>,
    /// Conversations deleted once idle.
    pub(super) ephemeral: HashSet<String>,
    /// The Master's conversations, as the worker marks them.
    pub(super) masters: HashSet<String>,
    /// Idle managers whose tree works, as `list_agents` marks them.
    pub(super) team_working: HashSet<String>,
    /// When auto-delete deletes each exited conversation it will, by conversation.
    pub(super) deletes: HashMap<String, i64>,
    /// When each live agent's status was last reported, while it reports no
    /// more, by conversation.
    pub(super) stale: HashMap<String, i64>,
    /// When a Stop reached each live agent that has not exited since, by
    /// conversation.
    pub(super) stopping: HashMap<String, i64>,
    /// The older harness build each live agent runs, while a launch starts a
    /// newer one, by conversation.
    pub(super) builds: HashMap<String, vendetta_protocol::StaleBuild>,
    /// Project sandboxes' agents and conversations, by their handles.
    pub(super) sandboxes: crate::sandboxes_ui::Sandboxes,
    /// Every sandbox project, agents or none, as `list_sandboxes` lists them.
    pub(super) sandbox_projects: Vec<crate::sandboxes_ui::Project>,
    /// The worker said which there are.
    pub(super) sandboxes_read: bool,
    /// The projects other people share with this one, agents or none.
    pub(super) received: Vec<vendetta_protocol::rpc::people::ReceivedShare>,
    /// The worker said which they are.
    pub(super) shares_read: bool,
    /// The exited chats the apps list, as the app plugin's `ended_chats`
    /// gives them.
    pub(super) ended: Vec<vendetta_protocol::services::EndedChat>,
    /// Conversations a project file declares, by conversation.
    pub(super) declared: HashMap<String, crate::project_file_ui::Mark>,
    /// Every project file and its declared agents, as `project_files` lists them.
    pub(super) files: Vec<crate::project_file_ui::File>,
    /// Why the last `project_files` did not read back.
    pub(super) files_error: Option<String>,
    /// The project records, as `list_projects` lists them.
    pub(super) projects: Vec<ListedProject>,
    /// The kinds of run their places make.
    pub(super) runs: Vec<vendetta_app_wire::RunKind>,
    /// The fleet's workers that are runs, by name, each with its kind.
    pub(super) run_workers: HashMap<String, vendetta_app_wire::RunKind>,
    /// Each record's index in `projects`, by id.
    pub(super) project_ids: HashMap<String, usize>,
    /// This worker's checkouts, deepest first, with their record's index.
    pub(super) host_checkouts: Vec<(String, usize)>,
    /// Each live agent's project id and checkout, by provider and PID; the
    /// wire's agent does not read them.
    pub(super) agent_projects: HashMap<(String, u32), Located>,
    /// Each history entry's project id and checkout, by its agent key, as
    /// `agent_projects`.
    pub(super) entry_projects: HashMap<(String, String, u32, String), Located>,
    /// Each live agent's checkout branch, by provider and PID, where it has one.
    pub(super) agent_branches: HashMap<(String, u32), String>,
    /// This worker's name in its coordinator's fleet (`coordinator_status`);
    /// none off a coordinator, where a host's own agents name no place.
    pub(super) own_worker: Option<String>,
    /// Its id there, which wraps its conversations' keys elsewhere in the fleet.
    pub(super) own_worker_id: Option<String>,
    /// The owner's pins and manual order, and when each conversation was created.
    pub(super) order: order::Order,
}

impl Teams {
    /// Whether a project of one's own, a sandbox's included, goes by `name`.
    pub(super) fn has_project(&self, name: &str) -> bool {
        self.projects
            .iter()
            .any(|listed| listed.record.name == name)
            || self
                .sandbox_projects
                .iter()
                .any(|project| project.name == name)
    }

    /// What to say of the project `title`, of `by`'s if someone's, that nothing lists.
    pub(super) fn unlisted(&self, title: &str, by: Option<&str>) -> String {
        match by {
            _ if !self.shares_read => {
                "What others share with you is still being read. Try again in a moment.".into()
            }
            Some(by) => format!("{title} is not shared with you by {by}, or no longer."),
            None => format!("{title} is no longer listed."),
        }
    }

    /// The project another person shares that lists call `title`.
    pub(super) fn shared_project(&self, title: &str) -> Option<crate::launch_ui::SharedProject> {
        let share = self.received.iter().find(|share| {
            vendetta_app_wire::project_title(&share.project, Some(&share.by)) == title
        })?;
        Some(crate::launch_ui::SharedProject {
            person: share.person.clone(),
            project: share.project.clone(),
            by: share.by.clone(),
            gone: crate::launch_ui::ShareGone::of(share.state),
        })
    }

    /// The workers that are runs, in one order.
    pub(super) fn run_worker_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.run_workers.keys().cloned().collect();
        names.sort();
        names
    }

    /// Takes `list_projects`'s records and indexes them.
    pub(super) fn set_projects(&mut self, projects: Vec<ListedProject>) {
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
    pub(super) fn record(&self, id: &str) -> Option<&ListedProject> {
        self.projects.get(*self.project_ids.get(id)?)
    }

    /// The project id and checkout `list_agents` and `list_history` give each
    /// agent and entry, and each live agent's branch, read from their replies.
    pub(super) fn read_projects(
        &mut self,
        agents: &[serde_json::Value],
        history: &[serde_json::Value],
    ) {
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
    pub(super) fn agent_record(
        &self,
        agent: &vendetta_protocol::agent::Agent,
    ) -> Option<(&ListedProject, Option<CheckoutRef>)> {
        let (id, checkout) = self
            .agent_projects
            .get(&(agent.provider.to_string(), agent.pid))?;
        Some((self.record(id)?, checkout.clone()))
    }

    /// A live agent's checkout branch; empty when it has none.
    pub(super) fn agent_branch(&self, agent: &vendetta_protocol::agent::Agent) -> &str {
        self.agent_branches
            .get(&(agent.provider.to_string(), agent.pid))
            .map_or("", String::as_str)
    }

    /// The record whose checkout on this worker holds `folder`, and that
    /// checkout, the deepest.
    pub(super) fn record_at(&self, folder: &str) -> Option<(&ListedProject, CheckoutRef)> {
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
    pub(super) fn entry_record(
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
    pub(super) fn sandbox_project(&self, name: &str) -> Option<&crate::sandboxes_ui::Project> {
        self.sandbox_projects
            .iter()
            .find(|project| project.name == name)
    }

    /// The places `list_agents` and `list_history` give each conversation.
    pub(super) fn listed(agents: &[serde_json::Value], history: &[serde_json::Value]) -> Self {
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
            if let (Some(provider), Some(pid)) = (
                value["provider"]
                    .as_str()
                    .filter(|provider| !provider.is_empty()),
                value["pid"]
                    .as_u64()
                    .and_then(|pid| u32::try_from(pid).ok()),
            ) {
                if let Some(key) = value["conversation_key"].as_str() {
                    teams
                        .live
                        .insert((provider.to_owned(), pid), key.to_owned());
                }
                if let Some(process_key) =
                    value["process_key"].as_str().filter(|key| !key.is_empty())
                {
                    teams
                        .processes
                        .insert(process_key.to_owned(), (provider.to_owned(), pid));
                }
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
    pub(super) fn under(&self, key: &str, manager: &str) -> bool {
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
    pub(super) fn managers_of(&self, key: &str) -> &[String] {
        self.managed_by.get(key).map_or(&[], Vec::as_slice)
    }

    /// A live agent's conversation.
    pub(super) fn key(&self, agent: &vendetta_protocol::agent::Agent) -> Option<&str> {
        self.live
            .get(&(agent.provider.to_string(), agent.pid))
            .map(String::as_str)
    }

    /// The managers of a live agent, oldest first; none in no team.
    pub(super) fn agent_managers(&self, agent: &vendetta_protocol::agent::Agent) -> &[String] {
        self.key(agent).map_or(&[], |key| self.managers_of(key))
    }

    /// What the chooser shows of a live agent's state.
    pub(super) fn shown(&self, agent: &vendetta_protocol::agent::Agent) -> Shown {
        self.shown_of(self.key(agent), agent.state)
    }

    /// What the chooser shows of the conversation `key` in `state`: Team
    /// working for an idle manager whose tree works, else its own state.
    pub(super) fn shown_of(&self, key: Option<&str>, state: State) -> Shown {
        Shown::of(
            state,
            key.is_some_and(|key| self.team_working.contains(key)),
        )
    }

    pub(super) fn manages(&self, agent: &vendetta_protocol::agent::Agent) -> bool {
        self.key(agent)
            .is_some_and(|key| self.managers.contains(key))
    }

    /// A conversation's name, for confirmations.
    pub(super) fn name(&self, key: &str) -> String {
        self.names
            .get(key)
            .cloned()
            .unwrap_or_else(|| "an agent no longer listed".into())
    }

    /// The listed names of these managers, shortened as tags show them.
    pub(super) fn manager_names<'a>(
        &self,
        managers: impl IntoIterator<Item = &'a String>,
    ) -> Vec<String> {
        managers
            .into_iter()
            .filter_map(|manager| team::manager_name(self.names.get(manager)?))
            .collect()
    }

    /// The member tag of the conversation `key`: `↳` and its managers'
    /// names, none when it is in no team or none of them is listed.
    pub(super) fn member_tag(&self, key: &str) -> Option<String> {
        team::managers_tag(&self.manager_names(self.managers_of(key)))
    }

    /// The mark of `key` drawn beneath `manager`: its other managers.
    pub(super) fn others_tag(&self, key: &str, manager: &str) -> Option<String> {
        team::others_tag(
            &self.manager_names(self.managers_of(key).iter().filter(|m| *m != manager)),
        )
    }

    /// How many members a manager's team has.
    pub(super) fn members(&self, manager: &str) -> usize {
        self.managed_by
            .values()
            .filter(|managers| managers.iter().any(|key| key == manager))
            .count()
    }
}

/// An agent a team action names: its conversation, and what the chooser
/// knows of it to refuse what the worker would.
#[derive(Clone, Debug)]
pub(in crate::ui) struct TeamAgent {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) project: String,
    pub(super) cwd: String,
    pub(super) provider: String,
    pub(super) master: bool,
    pub(super) manager: bool,
    /// Its managers, oldest first.
    pub(super) managers: Vec<String>,
    /// It is a conversation of the history whose agent has exited.
    pub(super) exited: bool,
}

/// A team change's outcome: what happened and a warning, or why not.
pub(in crate::ui) type TeamOutcome = Result<(String, Option<String>), String>;

// The same unfiltered projection defines both displayed archive parents and
// parent-selection deletion scope. Topic lookup still uses exact identities.
/// The chooser's remembered choices, beside its other state.
pub(super) fn chooser_state() -> std::path::PathBuf {
    vendetta_protocol_rt::state_directory().join("chooser.json")
}

/// The chooser's remembered choices.
pub(in crate::ui) fn chooser_choices() -> serde_json::Value {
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
    let saved =
        vendetta_protocol_rt::private_state_directory(&vendetta_protocol_rt::state_directory())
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
pub(in crate::ui) fn file_actions(file: &crate::project_file_ui::File) -> Option<&'static str> {
    Some(match file.state {
        // One that does not check is never trusted; its trusted folder can
        // be untrusted.
        _ if file.error.is_some() && !file.trusted => return None,
        "untrusted" => "trust project file",
        _ if !file.pending.is_empty() => "approve",
        _ => "untrust project file",
    })
}

#[derive(Clone, Copy)]
pub(in crate::ui) enum Mark {
    Mute,
    Keep,
}

/// What the chooser says of a mark.
pub(super) struct MarkWords {
    /// The key's footer hint: to mark, to unmark.
    pub(super) hints: (&'static str, &'static str),
    /// While a change is in flight: marking, unmarking.
    pub(super) progress: (&'static str, &'static str),
    pub(super) busy: &'static str,
    /// Nothing to change: among the tagged rows, in the selection.
    pub(super) empty: (&'static str, &'static str),
    pub(super) failed: &'static str,
}

impl Mark {
    pub(super) fn set(self, teams: &Teams) -> &HashSet<String> {
        match self {
            Mark::Mute => &teams.muted,
            Mark::Keep => &teams.kept,
        }
    }

    pub(super) fn set_mut(self, teams: &mut Teams) -> &mut HashSet<String> {
        match self {
            Mark::Mute => &mut teams.muted,
            Mark::Keep => &mut teams.kept,
        }
    }

    pub(super) fn words(self) -> MarkWords {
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
    pub(super) fn done(self, count: usize, on: bool) -> String {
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

/// What a mute or keep did: the conversations it changed and whether they
/// are marked now, or why it failed.
pub(in crate::ui) type MarkOutcome = Result<(Vec<String>, bool), String>;

impl App {
    /// A live agent as team actions name it, once the worker has listed it.
    pub(super) fn team_agent(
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
            exited: false,
            key,
        })
    }

    /// Whether `pid` is the handle of another worker's agent or conversation.
    pub(super) fn on_another_worker(&self, pid: u32) -> bool {
        self.sandbox(pid)
            .is_some_and(|sandbox| sandbox.worker.is_some())
    }

    /// Whether a row stands for another worker's agent or conversation.
    pub(super) fn row_elsewhere(&self, row: &Row) -> bool {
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
    pub(super) fn elsewhere_agents(&self, row: &Row) -> Vec<TeamAgent> {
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
                        exited: false,
                    });
                named.key.clone_from(&sandbox.conversation_key);
                Some(named)
            })
            .collect()
    }

    /// A recorded conversation as team actions name it.
    pub(super) fn entry_agent(&self, entry: &vendetta_protocol::history::Entry) -> TeamAgent {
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
            exited: entry.exited,
            key,
        }
    }

    /// The agents a tab, pane, or conversation row stands for.
    pub(super) fn row_team_agents(&self, row: &Row) -> Vec<TeamAgent> {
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
    pub(super) fn tagged_team_agents(&self) -> Vec<TeamAgent> {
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
    pub(super) fn selected_team_agents(&self) -> Vec<TeamAgent> {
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
    pub(super) fn team_refusal(&self, members: &[TeamAgent]) -> Option<String> {
        members
            .iter()
            .any(|member| member.master)
            .then(|| "The Master never joins a team; untag it.".into())
    }

    /// Whether a row stands for one agent, a manager.
    pub(super) fn manages(&self, row: &Row) -> bool {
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
    pub(super) fn row_conversation(&self, row: &Row) -> Option<String> {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return Some(self.conversation(entry));
        }
        if let Some(key) = row.key.strip_prefix(ENDED_ROW) {
            return Some(key.to_owned());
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
    pub(super) fn row_member_tag(&self, row: &Row) -> Option<String> {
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
    pub(super) fn placeholders<'a>(
        &self,
        file: &'a crate::project_file_ui::File,
    ) -> impl Iterator<Item = &'a crate::project_file_ui::Agent> {
        file.agents
            .iter()
            .filter(|agent| !matches!(agent.state, "running" | "superseded"))
    }

    /// Whether the agents filter and the needs-you filter show a placeholder.
    pub(super) fn placeholder_listed(&self, agent: &crate::project_file_ui::Agent) -> bool {
        let shown = if agent.provider.is_empty() {
            self.agent_filter == View::All
        } else {
            self.agent_filter.matches_provider(&agent.provider)
        };
        shown && (!self.attention_only || matches!(agent.state, "failed" | "awaiting_approval"))
    }

    /// What a search finds a placeholder by: the words its row shows and the
    /// worker's code.
    pub(super) fn placeholder_text(agent: &crate::project_file_ui::Agent) -> String {
        let reason = agent.reason.as_deref().unwrap_or_default();
        format!(
            "{} {} {} {reason} {}",
            agent.shown_name(),
            agent.id,
            agent.state,
            vendetta_kit::files::reason_label(reason)
        )
        .folded()
    }

    /// A project row's mark for its file, while it needs the owner.
    pub(super) fn file_span(&self, row: &Row) -> Option<Span<'static>> {
        let icon = self.row_file(row)?.icon()?;
        Some(Span::styled(
            format!(" {}", self.icons.get(icon)),
            Style::default().fg(match icon {
                Icon::Invalid => RED,
                _ => YELLOW,
            }),
        ))
    }

    /// The project file the project row `row` speaks for: of several workers'
    /// of its name, the first that needs the owner.
    pub(super) fn row_file(&self, row: &Row) -> Option<&crate::project_file_ui::File> {
        if row.kind != Kind::Session {
            return None;
        }
        let mut files = self.files_named(&row.label);
        let first = files.next()?;
        let Some(second) = files.next() else {
            return Some(first);
        };
        [first, second]
            .into_iter()
            .chain(files)
            .find(|file| file.icon().is_some())
    }

    /// The files of the project named `name`: one, unless several workers run
    /// one of that name.
    pub(super) fn files_named<'a>(
        &'a self,
        name: &str,
    ) -> impl Iterator<Item = &'a crate::project_file_ui::File> {
        self.teams
            .files
            .iter()
            .filter(move |file| file.project == name)
    }

    /// The project file at `place`.
    pub(super) fn file_at(&self, place: &str) -> Option<&crate::project_file_ui::File> {
        self.teams.files.iter().find(|file| file.place() == place)
    }

    /// The file a schedule comes from: of two in one folder, the one that
    /// lists it.
    pub(super) fn file_of_schedule(
        &self,
        source: &vendetta_schedule::Source,
    ) -> Option<&crate::project_file_ui::File> {
        let mut files = self
            .teams
            .files
            .iter()
            .filter(|file| file.folder == source.folder);
        let first = files.clone().next();
        files
            .find(|file| {
                file.schedules
                    .iter()
                    .any(|schedule| schedule.id == source.id)
            })
            .or(first)
    }

    /// The project file the trust key decides on at `row`: its own, the one
    /// it is listed beneath or declared in, else its project's.
    pub(super) fn decided_file(&self, row: &Row) -> Option<&crate::project_file_ui::File> {
        let listed =
            |key: &str| self.file_at(key.strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX)?);
        if row.kind == Kind::Session {
            return self.row_file(row);
        }
        listed(&row.key)
            .or_else(|| listed(row.parent.as_deref()?))
            .or_else(|| {
                let mark = self.row_declared(row)?;
                self.file_at(&crate::project_file_ui::place(
                    &mark.folder,
                    mark.worker.as_deref(),
                ))
            })
            .or_else(|| self.row_file(&self.rows[self.current_project()?]))
    }

    /// The project file a project's file row stands for.
    pub(super) fn file_of_row(&self, row: &Row) -> Option<&crate::project_file_ui::File> {
        self.file_at(
            row.key
                .strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX)?,
        )
    }

    /// The declared agent a row stands for while it is not running.
    pub(super) fn placeholder(
        &self,
        row: &Row,
    ) -> Option<(
        &crate::project_file_ui::File,
        &crate::project_file_ui::Agent,
    )> {
        let rest = row.key.strip_prefix(crate::project_file_ui::ROW_PREFIX)?;
        let (place, id) = rest.rsplit_once('\x1f')?;
        let file = self.file_at(place)?;
        Some((file, file.agents.iter().find(|agent| agent.id == id)?))
    }

    /// A listed row's project-file mark: its conversation's `declared`, or
    /// superseded when its file no longer manages it.
    pub(super) fn row_declared(&self, row: &Row) -> Option<crate::project_file_ui::Mark> {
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
                worker: file.worker.clone(),
                id: agent.id.clone(),
                state: agent.state.to_owned(),
                reason: agent.reason.clone(),
            })
        })
    }

    /// A declared row's badges: the file's mark and its state's icon, or a
    /// superseded one's mark alone.
    pub(super) fn declared_badges(&self, state: &str, reason: Option<&str>) -> String {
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
    pub(super) fn selection_detail(&self) -> Option<Vec<Line<'static>>> {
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
                    "{} {} in {}/vendetta.toml{}",
                    self.icons.get(Icon::Declared),
                    agent.id,
                    file.folder.trim_end_matches('/'),
                    file.on()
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
    pub(super) fn named_in_file(&self) -> Option<String> {
        let (folder, on, id) = match self
            .rows
            .get(self.selected)
            .and_then(|row| self.placeholder(row))
        {
            Some((file, agent)) if self.focus == Focus::Tree => {
                (file.folder.clone(), file.on(), agent.id.clone())
            }
            _ => {
                let key = match self.selected_entry() {
                    Some(entry) => self.conversation(entry),
                    None => self.row_conversation(self.rows.get(self.selected)?)?,
                };
                let mark = self.teams.declared.get(&key)?;
                let on = crate::project_file_ui::on(mark.worker.as_deref());
                (mark.folder.clone(), on, mark.id.clone())
            }
        };
        Some(format!(
            "Its project's vendetta.toml names it; rename it there: name in [agents.{id}] of {}/vendetta.toml{on}.",
            folder.trim_end_matches('/')
        ))
    }

    /// What the trust key does for the selection, when it applies: in the
    /// tree, on a project with a file, or a declared agent awaiting approval
    /// or whose file is untrusted.
    pub(super) fn trust_hint(&self) -> Option<&'static str> {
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

    /// The manager whose team model and effort the team choice key changes:
    /// the selection's one manager.
    pub(super) fn team_choice_manager(&self) -> Result<TeamAgent, String> {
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

    /// The conversations a mark's key changes, the tagged agents' or else
    /// the selection's, and whether it marks them: not when every one is
    /// marked already. `tagged` false takes the selection alone.
    pub(super) fn mark_targets(
        &self,
        mark: Mark,
        tagged: bool,
    ) -> Result<(Vec<String>, bool), String> {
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
    pub(super) fn marking(&mut self, mark: Mark) -> &mut Option<mpsc::Receiver<MarkOutcome>> {
        match mark {
            Mark::Mute => &mut self.muting,
            Mark::Keep => &mut self.keeping,
        }
    }
}
