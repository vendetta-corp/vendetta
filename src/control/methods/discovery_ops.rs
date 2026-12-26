//! Tmux session discovery, conversation/command lookup, live usage, scheduling discovery, and overview peeks.

use super::{
    Agent, Context, Control, HashMap, Pane, Path, PathBuf, Result, Stale, Terminal, TerminalRef,
    agents, ancestors, bail, conversation_key, discovery, ensure, fs, history, merge_live_limits,
    process_key, transcripts,
};
use serde_json::{Value, json};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SessionIdentity {
    pub(super) server: String,
    session_id: String,
}

pub(super) struct TmuxSession {
    pub(super) id: String,
    pub(super) tmux_session_id: String,
    pub(super) tmux_session_name: String,
    pub(super) cwd: String,
    pub(super) attached_clients: u32,
    pub(super) server: String,
    pub(super) activity: u64,
}

impl TmuxSession {
    /// As `list_tmux_sessions` shows it.
    pub(super) fn shown(self) -> vendetta_protocol::rpc::agents::TmuxSession {
        vendetta_protocol::rpc::agents::TmuxSession {
            id: self.id,
            tmux_session_id: self.tmux_session_id,
            tmux_session_name: self.tmux_session_name,
            cwd: self.cwd,
            attached_clients: self.attached_clients,
        }
    }
}

/// How many times a start names the Master again when it changed between the
/// scan that named it and the one that checked it.
pub(super) const MASTER_RENAMES: usize = 2;
/// How long an overview peek's missing transcript goes unsearched.
pub(super) const PEEK_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) type DiscoveredSessions = (Vec<TmuxSession>, Vec<(String, String)>);

impl Control {
    /// Whether the process of the agent or recorded conversation `id` names is
    /// proven exited.
    pub(super) fn agent_ended(&self, id: &str) -> bool {
        let process = if let Some(entry) = self.archives.get(id) {
            process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            )
        } else if let Ok((_, process)) = self.identity_keys(id) {
            process
        } else {
            return false;
        };
        super::process_gone(&process).is_ok_and(|(gone, _)| gone)
    }

    /// The folder of the agent `id` names, listed and still running, or as its
    /// history last had it once it has exited: what a read of its files needs.
    pub(super) fn folder_of(&mut self, id: &str) -> Result<String> {
        if self.agent_ended(id) {
            let (provider, session, ..) = self.message_target(id)?;
            return history::cwd_of(&provider, &session).context("No recorded folder");
        }
        let (_, agent) = self.resolve_recent(id)?;
        self.still(id)?;
        Ok(agent.cwd)
    }

    pub(super) fn message_target(
        &self,
        id: &str,
    ) -> Result<(String, String, String, Option<PathBuf>)> {
        if let Some(identity) = self.agents.get(id) {
            let conversation = conversation_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            );
            return Ok((
                identity.provider.to_string(),
                identity.session_id.clone(),
                conversation,
                self.transcript_paths.get(id).cloned().or_else(|| {
                    history::session_file(
                        &identity.boot,
                        &identity.provider,
                        identity.pid,
                        &identity.start,
                        &identity.session_id,
                    )
                }),
            ));
        }
        if let Some(entry) = self.archives.get(id) {
            let conversation = conversation_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
                &entry.session_id,
            );
            let hint = self.transcript_paths.get(id).cloned().or_else(|| {
                (!entry.session_file.is_empty()).then(|| entry.session_file.clone().into())
            });
            return Ok((
                entry.provider.clone(),
                entry.session_id.clone(),
                conversation,
                hint,
            ));
        }
        bail!("Unknown agent handle; call list_agents or list_history first")
    }

    /// Whether a conversation key names a live agent or a recorded conversation.
    pub(super) fn known_conversation(&mut self, key: &str) -> Result<bool> {
        let (_, panes) = self.snapshot()?;
        let mut live = panes
            .iter()
            .flat_map(|pane| &pane.agents)
            .chain(self.unplaced.iter().map(|found| &found.agent));
        if live.any(|agent| {
            vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id)
                == key
        }) {
            return Ok(true);
        }
        Ok(history::refresh(&panes, &self.unplaced, 2000)
            .iter()
            .any(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
            || !history::recorded(key).is_empty())
    }

    /// When the process of an agent, or an exited one's last, started. Known within one boot.
    pub(super) fn process_started_ms(&self, id: &str) -> Option<i64> {
        let (boot, start) = match self.agents.get(id) {
            Some(identity) => (&identity.boot, &identity.start),
            None => {
                let entry = self.archives.get(id)?;
                (&entry.boot, &entry.process_start)
            }
        };
        (boot == vendetta_ui_common::process::boot_id())
            .then(|| vendetta_protocol_rt::process::started_ms(start))
            .flatten()
    }

    /// The provider, session, and transcript hint of the live agent or
    /// recorded conversation a conversation key names.
    pub(super) fn conversation(&mut self, key: &str) -> Result<(String, String, Option<PathBuf>)> {
        let (_, panes) = self.snapshot()?;
        let live = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| &pane.agents)
            .chain(self.unplaced.iter().map(|found| &found.agent));
        let unplaced = &self.unplaced;
        conversation_target(
            key,
            live,
            |agent| {
                history::session_file(
                    vendetta_ui_common::process::boot_id(),
                    agent.provider.as_str(),
                    agent.pid,
                    &discovery::process_start(agent.pid),
                    &agent.session_id,
                )
            },
            || history::refresh(&panes, unplaced, 2000),
        )
        .context("Unknown conversation")
    }

    /// The slash commands a message can run in the live agent or recorded
    /// conversation a conversation key names, a live agent first. A live
    /// agent whose bridge reports them is asked through it; a recorded
    /// conversation resumes into a terminal.
    pub(super) fn commands(
        &mut self,
        key: &str,
        recorded: Option<history::Entry>,
    ) -> Result<vendetta_agents::agents::harness::commands::Commands> {
        use vendetta_agents::agents::harness::commands;
        let (_, panes) = self.snapshot()?;
        let placed = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (agent, Some(pane))));
        let live = placed
            .chain(self.unplaced.iter().map(|found| (&found.agent, None)))
            .find(|(agent, _)| {
                vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id)
                    == key
            });
        if let Some((agent, pane)) = live {
            let start = discovery::process_start(agent.pid);
            // A bridge that cannot answer leaves the vendored list.
            let reported = vendetta_agents::agents::interactive::read_commands(agent, &start)
                .ok()
                .flatten();
            let cwd = if agent.cwd.is_empty() {
                pane.map_or("", |pane| pane.cwd.as_str())
            } else {
                &agent.cwd
            };
            return Ok(commands::list(commands::Agent {
                provider: &agent.provider,
                reported,
                terminal: pane.is_some(),
                cwd,
            }));
        }
        let entry = match recorded {
            Some(entry) => entry,
            None => history::refresh(&panes, &self.unplaced, 2000)
                .into_iter()
                .find(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
                .context("Unknown conversation")?,
        };
        let provider =
            vendetta_base::harnesses::id_of(&entry.provider).context("Unknown provider")?;
        Ok(commands::list(commands::Agent {
            provider,
            reported: None,
            terminal: true,
            cwd: &entry.cwd,
        }))
    }

    /// The agent and the pane that shows it, if any.
    /// A live bridged session's own cost, the effort its next prompt runs with
    /// where no record tells it yet, and its account's limits from every
    /// reading there is: its harness's cache on disk, which it refreshes only now
    /// and then, and each of the account's live sessions' Mod, which reads them
    /// from every response. Best effort.
    pub(super) fn live_usage(
        &mut self,
        id: &str,
        info: &mut vendetta_agents::agents::harness::info::Info,
    ) {
        let Ok((_, agent)) = self.resolve(id) else {
            return;
        };
        let Some(start) = self.agents.get(id).map(|identity| identity.start.clone()) else {
            return;
        };
        let Ok(Some(reading)) = vendetta_agents::agents::interactive::read_usage(&agent, &start)
        else {
            return;
        };
        let (own, config) = (reading.usage, reading.config);
        if let (Some(model), Some(running)) = (info.model.as_mut(), reading.running) {
            running.complete(model);
        }
        if let (Some(session), Some(cost)) = (info.session.as_mut(), own.cost_usd) {
            session.cost_usd = Some(cost);
        }
        let mut readings = vec![own];
        // A conversation with no response yet has no transcript to find the
        // account's cache by; the helper names its configuration.
        if let Some(config) = &config {
            readings.extend(self.account_readings(config, Some(agent.pid)));
        }
        merge_live_limits(&agent.provider, info, config, readings);
    }

    /// What every live bridged session of the account `config` names, but
    /// `except`, read of its limits as of its last response.
    pub(super) fn account_readings(
        &mut self,
        config: &Path,
        except: Option<u32>,
    ) -> Vec<vendetta_harness::native::Usage> {
        let Ok((_, panes)) = self.snapshot() else {
            return Vec::new();
        };
        let same = |theirs: &Path| {
            theirs == config
                || fs::canonicalize(theirs).ok().is_some_and(|theirs| {
                    fs::canonicalize(config).is_ok_and(|config| config == theirs)
                })
        };
        let mut readings = Vec::new();
        let others = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| pane.agents.iter().map(move |other| (Some(pane), other)))
            .chain(self.unplaced.iter().map(|found| (None, &found.agent)))
            .filter(|(_, other)| {
                vendetta_agents::agents::harness::capabilities(other.provider.as_str()).has_mod
                    && Some(other.pid) != except
            });
        for (pane, other) in others {
            let start = Self::identity(pane, other).start;
            if let Ok(Some(reading)) =
                vendetta_agents::agents::interactive::read_usage(other, &start)
                && reading.config.as_deref().is_some_and(same)
            {
                readings.push(reading.usage);
            }
        }
        readings
    }

    pub(super) fn discover_sessions(&mut self) -> Result<Vec<TmuxSession>> {
        self.discover_sessions_and_history()
            .map(|(sessions, _)| sessions)
    }

    /// Discovers open tmux sessions along with `(project, cwd)` pairs from
    /// history so `list_tmux_sessions` does not scan and refresh history twice.
    pub(super) fn discover_sessions_and_history(&mut self) -> Result<DiscoveredSessions> {
        let (current, found) = self.terminals.sessions()?;
        if found.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let (server, panes) = self.snapshot()?;
        ensure!(
            current == server,
            "Tmux server changed during session discovery"
        );
        // Match a newly opened chooser's history, grouping each project at its
        // highest-ranked agent. Terminal activity alone misses use from chats and the apps.
        let mut ranks = HashMap::new();
        let mut projects = Vec::new();
        for (rank, entry) in history::refresh(&panes, &self.unplaced, usize::MAX)
            .into_iter()
            .enumerate()
        {
            ranks.entry(entry.project.clone()).or_insert(rank);
            projects.push((entry.project, entry.cwd));
        }
        let mut sessions = Vec::new();
        for session in found {
            let server = if session.server.is_empty() {
                server.clone()
            } else {
                session.server.clone()
            };
            let identity = SessionIdentity {
                server: server.clone(),
                session_id: session.id.clone(),
            };
            let id = if let Some((id, _)) = self
                .tmux_sessions
                .iter()
                .find(|(_, existing)| **existing == identity)
            {
                id.clone()
            } else {
                self.next += 1;
                let id = format!("tmux-session-{}-{}", self.namespace, self.next);
                self.tmux_sessions.insert(id.clone(), identity);
                id
            };
            sessions.push(TmuxSession {
                id,
                tmux_session_id: session.id,
                tmux_session_name: session.name,
                cwd: session.cwd,
                attached_clients: session.attached_clients,
                server,
                activity: session.activity,
            });
        }
        // Chats first, the Master's and the chats' project; then by use.
        sessions.sort_unstable_by(|a, b| {
            let chats =
                |session: &TmuxSession| session.tmux_session_name != vendetta_protocol::CHATS;
            chats(a)
                .cmp(&chats(b))
                .then_with(|| {
                    ranks
                        .get(&a.tmux_session_name)
                        .unwrap_or(&usize::MAX)
                        .cmp(ranks.get(&b.tmux_session_name).unwrap_or(&usize::MAX))
                })
                .then_with(|| b.activity.cmp(&a.activity))
                .then_with(|| a.tmux_session_name.cmp(&b.tmux_session_name))
                .then_with(|| a.tmux_session_id.cmp(&b.tmux_session_id))
        });
        Ok((sessions, projects))
    }

    /// Projects a new agent can start in beyond the open sessions: history's
    /// and project files' folders, and those kept from before, as
    /// [`agents::offered`] picks them. Every folder seen, the open sessions'
    /// too, is kept by its project's name. A sandbox's folder is left to its
    /// sandbox.
    pub(crate) fn known_projects(
        &mut self,
        open: &[(String, String)],
        mut found: Vec<(String, String)>,
    ) -> Vec<vendetta_protocol::rpc::agents::KnownProject> {
        let state = vendetta_protocol_rt::state_directory();
        found.extend(vendetta_projects::projects::file::folders());
        found.retain(|(name, folder)| !name.is_empty() && !Path::new(folder).starts_with(&state));
        let seen: Vec<(String, String)> = open.iter().chain(&found).cloned().collect();
        let now = chrono::Utc::now().timestamp_millis();
        if let Err(error) = vendetta_projects::projects::colors::remember(&seen, now) {
            eprintln!("vendetta: project folders not kept: {error:#}");
        }
        let kept = vendetta_projects::projects::colors::folders().unwrap_or_default();
        agents::offered(open, &found, &kept, |folder| Path::new(folder).is_dir())
    }

    /// Scheduling must distinguish an empty discovery result from unavailable
    /// process discovery before deciding that it is safe to start another agent.
    pub(crate) fn schedule_agents(&mut self) -> Result<Value> {
        self.schedule_agents_launching(None)
    }

    /// [`Self::schedule_agents`] while a run waits for the agent it just
    /// launched in `launched` (server, pane): that pane's harness process is
    /// not yet listed until its harness reports, and only it is let be.
    pub(crate) fn schedule_agents_launching(
        &mut self,
        launched: Option<(&str, &str)>,
    ) -> Result<Value> {
        let panes = self.terminals.panes()?;
        // This worker's agents alone: a run for another worker's goes there, and
        // another worker's agents carry fleet handles no prompt here resolves.
        let mut listed = self.call("list_agents", json!({"local": true}))?;
        let processes = discovery::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Scheduling process discovery is unavailable"
        );
        let agents = listed["agents"]
            .as_array()
            .context("Invalid agent discovery result")?;
        for pane in panes.iter().filter(|pane| {
            !pane.dead
                && launched.is_none_or(|(server, id)| !(pane.server == server && pane.id == id))
        }) {
            ensure!(
                processes.contains_key(&pane.pid),
                "Pane {} changed during scheduling discovery; refusing to launch",
                pane.id
            );
            for (&pid, (_, name)) in &processes {
                let mut parent = pid;
                let mut belongs = false;
                for _ in 0..128 {
                    if parent == pane.pid {
                        belongs = true;
                        break;
                    }
                    let Some((next, _)) = processes.get(&parent) else {
                        break;
                    };
                    if *next == parent {
                        break;
                    }
                    parent = *next;
                }
                if !belongs {
                    continue;
                }
                // Agents constantly start short-lived children. One that exited
                // since the process listing, reaped or not, cannot be an
                // untracked live agent.
                let command = match vendetta_protocol_rt::process::command_line(pid) {
                    Some(command) => command,
                    None if !vendetta_protocol_rt::process::alive(pid)
                        || vendetta_protocol_rt::process::zombie(pid) =>
                    {
                        continue;
                    }
                    None if others_program(name, vendetta_protocol_rt::process::owner(pid)) => {
                        continue;
                    }
                    None => bail!("A pane process is unreadable during scheduling discovery"),
                };
                if let Some(harness) =
                    vendetta_agents::agents::harness::detect::harness(name, &command)
                {
                    ensure!(
                        agents.iter().any(|agent| {
                            agent["pid"].as_u64() == Some(u64::from(pid))
                                && agent["provider"].as_str() == Some(harness.id().as_str())
                                && agent["pane"].as_str() == Some(pane.id.as_str())
                                && agent["server_key"].as_str() == Some(pane.server.as_str())
                        }),
                        "Agent process {pid} in pane {} lacks a stable scheduling identity",
                        pane.id
                    );
                }
            }
        }
        // Private scheduling discovery retains profile-specific transcript locations.
        // Generic session-root discovery cannot safely find isolated Master profiles.
        // Sandboxes' and people's agents, listed with this worker's, carry
        // handles only their route resolves: a schedule's run reaches them
        // through the worker's client, never this listing.
        let agents = listed["agents"]
            .as_array_mut()
            .context("Invalid agent discovery result")?;
        let mut own = Vec::with_capacity(agents.len());
        for mut agent in agents.drain(..) {
            let id = agent["id"].as_str().context("Agent lacks handle")?;
            let Ok((_, _, _, hint)) = self.message_target(id) else {
                continue;
            };
            agent["session_file"] = json!(hint);
            own.push(agent);
        }
        *agents = own;
        Ok(listed)
    }
    /// Gives each live overview agent with an exact transcript its newest
    /// messages as `peek`, oldest first, each one plain paragraph. A transcript
    /// that cannot be read leaves the agent without one.
    pub(super) fn peek<'a>(
        &mut self,
        lists: impl IntoIterator<Item = &'a mut Vec<vendetta_protocol::rpc::overview::OverviewAgent>>,
    ) {
        let mut peeks = HashMap::new();
        let mut seen_replies = std::collections::HashSet::new();
        for agents in lists {
            for agent in agents.iter_mut() {
                let id = agent.id.clone();
                let reply_key = if agent.conversation_key.is_empty() {
                    id.clone()
                } else {
                    agent.conversation_key.clone()
                };
                seen_replies.insert(reply_key.clone());
                let cached = self.peeks.remove(&id);
                // A transcript not found is searched for again only after a while.
                if let Some(Err(missed)) = cached
                    && missed.elapsed() < PEEK_RETRY
                {
                    peeks.insert(id, Err(missed));
                    agent.last_reply_ms = self.last_replies.get(&reply_key).copied();
                    continue;
                }
                let found = self
                    .message_target(&id)
                    .and_then(|(provider, session_id, _, hint)| {
                        transcripts::peek(
                            &provider,
                            &session_id,
                            hint.as_deref(),
                            cached.as_ref().and_then(|cached| cached.as_ref().ok()),
                        )
                    });
                let Ok(Some(peek)) = found else {
                    peeks.insert(id, Err(std::time::Instant::now()));
                    agent.last_reply_ms = self.last_replies.get(&reply_key).copied();
                    continue;
                };
                let final_reply = peek
                    .messages
                    .iter()
                    .filter(|m| !m.owner && !m.response && !m.text.trim().is_empty() && m.ts_ms > 0)
                    .map(|m| m.ts_ms)
                    .next_back();
                if let Some(ts) = final_reply {
                    self.last_replies.insert(reply_key, ts);
                    agent.last_reply_ms = Some(ts);
                } else if let Some(&ts) = self.last_replies.get(&reply_key) {
                    agent.last_reply_ms = Some(ts);
                } else {
                    agent.last_reply_ms = vendetta_protocol::overview::reply_ms_from_peek(
                        &agent.state,
                        peek.messages
                            .iter()
                            .map(|m| (m.owner, m.response, m.text.as_str(), m.ts_ms)),
                    );
                }
                agent.peek = Some(
                    peek.messages
                        .iter()
                        .map(|message| vendetta_protocol::rpc::overview::PeekMessage {
                            owner: message.owner,
                            response: message.response,
                            text: crate::worker::notifications::excerpt(&message.text),
                            ts_ms: message.ts_ms,
                        })
                        .collect(),
                );
                peeks.insert(id, Ok(peek));
            }
        }
        // Only agents still listed keep a cached peek and reply timestamp.
        self.peeks = peeks;
        self.last_replies
            .retain(|key, _| seen_replies.contains(key));
    }

    /// The real project session and the Master's folder, never title inference.
    pub(super) fn master_handle(&mut self, project: &str) -> Result<Option<String>> {
        let (_, panes) = self.snapshot()?;
        let mut candidates = panes
            .iter()
            .filter(|pane| !pane.dead && pane.project() == project)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (pane, agent)))
            .filter(|(_, agent)| vendetta_protocol_rt::is_master_directory(&agent.cwd));
        let Some((pane, agent)) = candidates.next() else {
            return Ok(None);
        };
        ensure!(
            candidates.next().is_none() && pane.agents.len() == 1,
            "Master project has ambiguous live agents"
        );
        let processes = discovery::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Master process discovery unavailable"
        );
        vendetta_agents::agents::launch::ensure_master_panes_absent(
            project,
            panes
                .iter()
                .filter(|other| other.server != pane.server || other.id != pane.id),
            &processes,
        )?;
        let identity = Self::identity(Some(pane), agent);
        ensure!(
            !identity.start.is_empty() && !identity.pane_start.is_empty(),
            "Master process identity unavailable"
        );
        Ok(Some(self.handle(identity)))
    }

    /// Whether the caller is the exact Master of `project` or runs under it.
    /// Terminal-control guards reject a Master ancestor and so do not apply
    /// here; this authorizes the exact Master, not every pane's descendants.
    pub(in crate::control) fn caller_is_master(&mut self, project: &str) -> Result<bool> {
        ensure!(
            !project.is_empty(),
            "There is no Master here: [master.start] is not set"
        );
        let id = self
            .master_handle(project)?
            .context("No exact configured master is running")?;
        let (_, master) = self.resolve(&id)?;
        ensure!(
            !master.session_id.is_empty(),
            "Master lacks durable conversation identity"
        );
        let mut pid = self.caller();
        let processes = ancestors(pid);
        for _ in 0..128 {
            if pid == master.pid {
                return Ok(true);
            }
            let Some((parent, _)) = processes.get(&pid) else {
                break;
            };
            if *parent == pid {
                break;
            }
            pid = *parent;
        }
        Ok(false)
    }

    pub(super) fn master_candidate(&mut self, project: &str) -> Result<Option<(String, Pane)>> {
        // The Master is named from one scan and checked on the next: one that
        // changed between them (a session it just started) is named again.
        let mut renamed = 0;
        loop {
            let Some(id) = self.master_handle(project)? else {
                return Ok(None);
            };
            match self.controllable(&id) {
                Ok((pane, _)) => return Ok(Some((id, pane.context("Master has no terminal")?))),
                Err(error) if renamed < MASTER_RENAMES && error.is::<Stale>() => renamed += 1,
                Err(error) => return Err(error),
            }
        }
    }

    pub(super) fn master_receipt(
        &mut self,
        location: &TerminalRef,
    ) -> Result<vendetta_agents::agents::master_start::Receipt> {
        self.terminals.master_receipt(location)
    }

    pub(super) fn master_result(
        project: &str,
        pane: &Pane,
        created: bool,
    ) -> Result<vendetta_protocol::rpc::people::MasterStarted> {
        Ok(vendetta_protocol::rpc::people::MasterStarted {
            target: format!("{}:{}.{}", pane.session, pane.window, pane.id),
            tmux_session_id: pane.session.clone(),
            window: pane.window.clone(),
            pane: pane.id.clone(),
            server_key: pane.server.clone(),
            project: Some(project.to_owned()),
            created,
            receipt: Default::default(),
        })
    }
}

/// Whether the process `name`, whose command line cannot be read, is another user's and
/// not an agent by its name: macOS shows none of another user's, such as `sudo` or `top`
/// in a pane. An agent under `sudo` that runs as `node` or `python` passes for one too.
pub(super) fn others_program(name: &str, owner: Option<u32>) -> bool {
    owner.is_some_and(|owner| owner != vendetta_protocol_rt::process::uid())
        && vendetta_agents::agents::harness::detect::named(name).is_none()
        && !vendetta_harness::detect::versioned(name)
}

/// What a conversation key names, a live agent before a recorded
/// conversation: its provider, session, and transcript hint. The history is
/// read only when no live agent matches.
pub(super) fn conversation_target<'a>(
    key: &str,
    mut live: impl Iterator<Item = &'a Agent>,
    live_hint: impl Fn(&Agent) -> Option<PathBuf>,
    recorded: impl FnOnce() -> Vec<history::Entry>,
) -> Option<(String, String, Option<PathBuf>)> {
    if let Some(agent) = live.find(|agent| {
        vendetta_agents::agents::names::key(&agent.provider, agent.pid, &agent.session_id) == key
    }) {
        return Some((
            agent.provider.to_string(),
            agent.session_id.clone(),
            live_hint(agent),
        ));
    }
    recorded()
        .into_iter()
        .find(|entry| vendetta_agents::agents::lifecycle::conversation(entry) == key)
        .map(|entry| {
            let hint = (!entry.session_file.is_empty()).then(|| entry.session_file.into());
            (entry.provider, entry.session_id, hint)
        })
}
