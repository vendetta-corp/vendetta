//! Agent scanning, snapshot caching, handle allocation, and live target resolution.

use super::{
    Agent, Arc, Context, Control, Discovered, HashMap, MASTER, Pane, PathBuf, Result, SharedScan,
    Stale, Terminal, conversation_key, discovery, ensure, process_identity, process_key,
};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Identity {
    pub(super) boot: String,
    /// The host that shows the agent, empty outside every host.
    pub(super) server: String,
    pub(super) pane: String,
    pub(super) pane_pid: u32,
    pub(super) pane_start: String,
    pub(super) pid: u32,
    pub(super) start: String,
    pub(super) provider: vendetta_protocol::ProviderId,
    pub(super) session_id: String,
    pub(super) executable: std::path::PathBuf,
}

impl Identity {
    /// The same process with no conversation.
    fn unnamed(&self) -> Self {
        Self {
            session_id: String::new(),
            ..self.clone()
        }
    }
}

/// A snapshot as it was taken.
pub(super) struct Scan {
    pub(super) id: u64,
    pub(super) at: std::time::Instant,
    pub(super) server: String,
    /// Shared with every read that reuses it, never copied.
    pub(super) panes: Arc<Vec<Pane>>,
    /// The agents no pane holds.
    pub(super) unplaced: Arc<Vec<Discovered>>,
    /// The process table it read.
    pub(super) processes: std::sync::Arc<HashMap<u32, (u32, String)>>,
    /// `(process_start, executable)` for each pane and agent PID in this scan,
    /// read once when the scan is built.
    pub(super) pid_info: std::sync::Arc<HashMap<u32, (String, PathBuf)>>,
    /// The [`SCANS`] generation it was taken in.
    pub(super) generation: u64,
    /// The [`LAUNCHES`] generation it was taken in.
    pub(super) launches: u64,
    /// The names it titled agents with: a rename, the owner's or a project
    /// file's, makes it stale at once, before the watcher sees the change.
    pub(super) names: Arc<std::collections::BTreeMap<String, String>>,
}

pub(super) fn collect_pid_info(
    panes: &[Pane],
    unplaced: &[Discovered],
) -> HashMap<u32, (String, PathBuf)> {
    let mut pids = HashMap::new();
    let mut record = |pid: u32| {
        if pid != 0 {
            pids.entry(pid).or_insert_with(|| {
                (
                    discovery::process_start(pid),
                    vendetta_protocol_rt::process::executable(pid).unwrap_or_default(),
                )
            });
        }
    };
    for pane in panes {
        if pane.dead || pane.agents.is_empty() {
            continue;
        }
        record(pane.pid);
        for agent in &pane.agents {
            record(agent.pid);
        }
    }
    for found in unplaced {
        record(found.agent.pid);
    }
    pids
}

/// How old a scan a read reuses may be: the worker's watcher scans each
/// agent scan interval while anyone listens, so its newest scan serves, and
/// a read scans only when none is current. What changes agents makes the
/// scans before it stale at once ([`invalidate_scans`]), so a just-launched
/// agent shows in the next read.
pub(super) fn recent_read() -> std::time::Duration {
    crate::control::server::agent_scan() + std::time::Duration::from_millis(250)
}

vendetta_instance::instance_local! {
    /// Each launch, resume, create, or stop through the worker, and each change
    /// the watcher sees to agents' status records, names, teams, mutes, kept
    /// conversations, or project files, starts a new generation: no read reuses
    /// a scan of an earlier one.
    static SCANS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    /// Each launch, resume, create, or stop through the worker starts a new
    /// generation: a relayed read ([`RELAYED_READ`]) never reuses a scan from
    /// before one, so an agent the worker just started is listed.
    static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

vendetta_instance::instance_local! {
    /// Each write method bumps this so shared read caches rebuild after any write.
    static STATE_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
}

/// How long a connection's whole history answer is sent again unchanged,
/// as the shared listing's own cache keeps it.
pub(super) const HISTORY_REPLY: std::time::Duration = std::time::Duration::from_secs(2);

/// What a whole history answer was read from, besides its scan.
pub(super) struct HistoryInputs {
    pub(super) arguments: String,
    pub(super) listing: u64,
    pub(super) state: u64,
    pub(super) teams: Arc<vendetta_agents::agents::teams::Teams>,
    pub(super) mutes: Arc<vendetta_agents::agents::mutes::Mutes>,
    pub(super) kept: Arc<vendetta_agents::agents::kept::Kept>,
    pub(super) resumed: usize,
    /// The Master's project, which marks its conversations.
    pub(super) master: Option<&'static str>,
}

impl PartialEq for HistoryInputs {
    /// Teams, mutes and kept conversations are each replaced whole on a change.
    fn eq(&self, other: &Self) -> bool {
        self.arguments == other.arguments
            && self.listing == other.listing
            && self.state == other.state
            && Arc::ptr_eq(&self.teams, &other.teams)
            && Arc::ptr_eq(&self.mutes, &other.mutes)
            && Arc::ptr_eq(&self.kept, &other.kept)
            && self.resumed == other.resumed
            && self.master == other.master
    }
}

pub(super) struct HistoryReply {
    pub(super) inputs: HistoryInputs,
    pub(super) scan: u64,
    pub(super) at: std::time::Instant,
    pub(super) raw: Arc<str>,
}

pub(super) fn state_generation() -> u64 {
    STATE_GENERATION.load(std::sync::atomic::Ordering::Acquire)
}

pub(super) fn bump_state_generation() {
    STATE_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

pub(super) fn is_read_method(name: &str) -> bool {
    reads_recent_scan(name)
        || matches!(
            name,
            "agent_commands"
                | "agent_in_window"
                | "app_snapshot"
                | "auto_delete_plan"
                | "caller_identity"
                | "chat_log"
                | "chat_log_changes"
                | "chat_log_chats"
                | "chat_log_file"
                | "chat_log_page"
                | "chat_log_row"
                | "chat_people"
                | "check_links"
                | "check_project_file"
                | "conversation_unsaved"
                | "coordinator_status"
                | "deletions_list"
                | "expose_targets"
                | "fleet_resources"
                | "harness_logo"
                | "harnesses"
                | "launch_options"
                | "list_tmux_sessions"
                | "list_workers"
                | "notifications"
                | "page_state"
                | "person_notes"
                | "picture_targets"
                | "pins"
                | "waiting_deletions"
                | "preview_schedule"
                | "read_page"
                | "process_gone"
                | "process_replaced"
                | "project_files"
                | "prompts"
                | "read_agent"
                | "sandbox_projects"
                | "sandbox_stats"
                | "schedule_snapshot"
                | "screen"
                | "service_call"
                | "admin_service_call"
                | "proxy_call"
                | "service_reply"
                | "service_take"
                | "services"
                | "shares_with_me"
                | "team"
                | "tools_targets"
                | "ui_contributions"
                | "ui_page"
                | "ui_set_page"
                | "worker_status"
        )
}

/// Whether a call of another worker's changes nothing here, so that asking it
/// twice is as good as once: the reads above, and those of its own machine.
pub(crate) fn changes_nothing(method: &str) -> bool {
    is_read_method(method)
        || matches!(
            method,
            "agent_instructions"
                | "agent_place"
                | "host_list"
                | "host_options"
                | "jobs"
                | "prepare_agent_messages"
                | "read_agent_file"
                | "read_agent_file_image"
                | "read_final"
                | "sandbox_project_remove_plan"
                | "sandbox_runtimes"
                | "wait_for_agent"
        )
}

pub(super) fn scan_generation() -> u64 {
    SCANS.load(std::sync::atomic::Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn scan_generation_for_test() -> u64 {
    scan_generation()
}

pub(super) fn launch_generation() -> u64 {
    LAUNCHES.load(std::sync::atomic::Ordering::Acquire)
}

/// Makes every scan taken so far stale for reads.
pub(crate) fn invalidate_scans() {
    SCANS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
}

/// [`invalidate_scans`], for a launch or stop through the worker: stale for
/// relayed reads too.
pub(crate) fn agents_launched() {
    LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    invalidate_scans();
}

/// How old a scan the coordinator's link reads on may be, whatever status,
/// name, or team changed since: other workers' apps read this one's agents
/// through it as each of their transcripts changes, and while agents work
/// some status changes nearly every scan. The agent read is checked freshly
/// as it is read; only a launch or stop through the worker makes it stale.
pub(super) const RELAYED_READ: std::time::Duration = std::time::Duration::from_secs(2);

/// The methods that start, resume, or end agents: each makes the scans
/// before it stale once it returns.
pub(super) const CHANGES_AGENTS: &[&str] = &[
    "create_agent",
    "resume_agent",
    "close_agent",
    "kill_agent",
    "restart_agent",
    "close_idle_agent",
    "delete_agent",
    "delete_selection",
    "start_declared",
    "adopt_declared",
    "start_master",
    "confirm_master_start",
    "open_project",
    "process_gone",
    "process_replaced",
];

/// The reads a connection serves on a recent scan ([`Control::read`]):
/// they change nothing, and each checks again freshly what it then reads
/// of one agent. Writes, waits for an agent to appear, and `read_agent`,
/// which says whether an agent takes input now, scan afresh.
pub(crate) fn reads_recent_scan(method: &str) -> bool {
    matches!(
        method,
        "list_agents"
            | "list_history"
            | "list_order"
            | "list_projects"
            | "list_sandboxes"
            | "agent_info"
            | "overview"
            | "teams"
            | "people_overview"
            | "idle_agent_status"
            | "project_colors"
            | "read_agent_history"
            | "read_agent_messages"
            | "read_agent_progress"
            | "read_agent_tool"
            | "read_agent_todos"
            | "read_agent_question"
            | "read_agent_approval"
            | "read_agent_dialog"
            | "read_agent_page"
    )
}

/// The worker's newest scan ([`SharedScan`]): a read on another connection
/// reuses it while it is younger than [`recent_read`], so the subscribers an
/// `agents` event wakes list the scan that published it instead of each
/// scanning again. Concurrent misses wait for the in-flight scan instead of
/// each scanning `/proc` and the terminals in parallel. Writes never read it.
pub(super) trait Scans {
    fn offer(&self, scan: &Arc<Scan>);
    fn latest(&self) -> Option<Arc<Scan>>;
    fn acquire(&self, reuse: impl Fn(&Arc<Scan>) -> bool) -> Result<Arc<Scan>, InFlightGuard<'_>>;
}

pub(super) struct InFlightGuard<'a>(&'a SharedScan);

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.0.0.0.lock().unwrap_or_else(|p| p.into_inner());
        state.in_flight = false;
        self.0.0.1.notify_all();
    }
}

impl Scans for SharedScan {
    fn offer(&self, scan: &Arc<Scan>) {
        let mut state = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        let held = state
            .latest
            .clone()
            .and_then(|held| held.downcast::<Scan>().ok());
        if held.is_none_or(|held| held.at < scan.at) {
            state.latest = Some(scan.clone());
        }
    }

    fn latest(&self) -> Option<Arc<Scan>> {
        self.0
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .latest
            .clone()?
            .downcast::<Scan>()
            .ok()
    }

    fn acquire(&self, reuse: impl Fn(&Arc<Scan>) -> bool) -> Result<Arc<Scan>, InFlightGuard<'_>> {
        let mut state = self.0.0.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if !state.in_flight {
                if let Some(scan) = state
                    .latest
                    .clone()
                    .and_then(|held| held.downcast::<Scan>().ok())
                    && reuse(&scan)
                {
                    return Ok(scan);
                }
                state.in_flight = true;
                return Err(InFlightGuard(self));
            }
            state = self.0.1.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }
}

impl Control {
    pub(super) fn snapshot(&mut self) -> Result<(String, Arc<Vec<Pane>>)> {
        let server = self.terminals.server_key()?;
        // Within one read that opened a scope, every listing it composes is
        // of the same moment.
        if let (Some(since), Some(scan)) = (self.scope, &self.recent)
            && scan.at >= since
            && scan.server == server
        {
            self.unplaced = scan.unplaced.clone();
            return Ok((scan.server.clone(), scan.panes.clone()));
        }
        // Single-flight across shared connections: one thread scans at a time,
        // and concurrent readers wait for and reuse that scan if it is usable.
        // Outside a read's scope (writes, `read_agent`) none is: they guard
        // on the agent's state as it is now.
        let shared = self.shared.clone();
        let _in_flight = match shared.as_ref() {
            Some(shared) => match shared.acquire(|scan| {
                self.adopts
                    && self.forgotten.is_none_or(|at| at < scan.at)
                    && scan.server == server
                    && self.scope.is_some_and(|since| {
                        (scan.at >= since
                            && (scan.generation == scan_generation()
                                || (self.coordinator_link && scan.launches == launch_generation())))
                            || self.usable_scan(scan, recent_read())
                    })
            }) {
                Ok(scan) => {
                    self.unplaced = scan.unplaced.clone();
                    let result = (scan.server.clone(), scan.panes.clone());
                    self.recent = Some(scan);
                    return Ok(result);
                }
                Err(guard) => Some(guard),
            },
            None => None,
        };
        // Of the generation it starts in: a change while it runs makes it stale.
        let (generation, launches) = (scan_generation(), launch_generation());
        let names = vendetta_agents::agents::names::current();
        let mut panes = self.terminals.panes()?;
        self.unplaced = Arc::new(self.monitor.refresh(&mut panes));
        self.terminals.observe_master_start(&server, &panes);
        let master = self.master_project();
        for pane in &mut panes {
            vendetta_agents::agents::screen_prompts::apply(
                pane,
                &*self.terminals,
                self.monitor.unseen(),
            );
            let project = pane.project().to_owned();
            for agent in &mut pane.agents {
                if vendetta_agents::agents::master_start::is_master(master, &project, &agent.cwd) {
                    agent.title = MASTER.into();
                }
            }
        }
        static SCAN_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let pid_info = collect_pid_info(&panes, &self.unplaced);
        let scan = Arc::new(Scan {
            id: SCAN_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            at: std::time::Instant::now(),
            server: server.clone(),
            panes: Arc::new(panes),
            unplaced: self.unplaced.clone(),
            processes: self.monitor.processes(),
            pid_info: Arc::new(pid_info),
            generation,
            launches,
            names,
        });
        if let Some(shared) = &self.shared {
            shared.offer(&scan);
        }
        let panes = scan.panes.clone();
        self.recent = Some(scan);
        Ok((server, panes))
    }

    pub(super) fn identity(pane: Option<&Pane>, agent: &Agent) -> Identity {
        Self::identity_with(pane, agent, None)
    }

    pub(super) fn identity_with(
        pane: Option<&Pane>,
        agent: &Agent,
        pid_info: Option<&HashMap<u32, (String, PathBuf)>>,
    ) -> Identity {
        let start_of = |pid: u32| {
            pid_info
                .and_then(|map| map.get(&pid).map(|(start, _)| start.clone()))
                .unwrap_or_else(|| discovery::process_start(pid))
        };
        let exe_of = |pid: u32| {
            pid_info
                .and_then(|map| map.get(&pid).map(|(_, exe)| exe.clone()))
                .unwrap_or_else(|| {
                    vendetta_protocol_rt::process::executable(pid).unwrap_or_default()
                })
        };
        Identity {
            boot: vendetta_ui_common::process::boot_id().to_owned(),
            server: pane.map(|pane| pane.server.clone()).unwrap_or_default(),
            pane: pane.map(|pane| pane.id.clone()).unwrap_or_default(),
            pane_pid: pane.map_or(0, |pane| pane.pid),
            pane_start: pane.map(|pane| start_of(pane.pid)).unwrap_or_default(),
            pid: agent.pid,
            start: start_of(agent.pid),
            provider: agent.provider.clone(),
            session_id: agent.session_id.clone(),
            executable: exe_of(agent.pid),
        }
    }

    pub(super) fn recent_pid_info(&self) -> Option<Arc<HashMap<u32, (String, PathBuf)>>> {
        self.recent.as_ref().map(|scan| Arc::clone(&scan.pid_info))
    }

    pub(super) fn recent_scan_id(&self) -> u64 {
        self.recent.as_ref().map_or(0, |scan| scan.id)
    }

    pub(super) fn handle(&mut self, identity: Identity) -> String {
        if let Some(id) = self.agent_ids.get(&identity) {
            return id.clone();
        }
        if let Some(id) = self.take_name(&identity) {
            return id;
        }
        self.next += 1;
        let id = format!("agent-{}-{}", self.namespace, self.next);
        self.agents.insert(id.clone(), identity.clone());
        self.agent_ids.insert(identity, id.clone());
        id
    }

    pub(super) fn describe(
        id: &str,
        pane: Option<&Pane>,
        agent: &Agent,
        identity: &Identity,
    ) -> vendetta_protocol::rpc::agents::Described {
        let process_key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        let conversation_key = conversation_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let located = vendetta_projects::projects::registry::locate(&agent.cwd);
        let project_name = vendetta_projects::projects::registry::name_of(&located.id);
        let mut project = discovery::project(&agent.cwd);
        // Its folder removed, it stays in the project it was in.
        if let Some(name) = &project_name
            && located.id != vendetta_protocol::rpc::projects::CHATS_ID
            && vendetta_projects::projects::registry::gone(&agent.cwd)
        {
            project = name.clone();
        }
        let carried =
            vendetta_agents::agents::session_profiles::carried(agent.pid, &identity.start)
                .unwrap_or_default();
        let mut described = vendetta_protocol::rpc::agents::Described {
            id: id.to_owned(),
            provider: agent.provider.to_string(),
            title: agent.title.clone(),
            state: agent.state,
            pid: agent.pid,
            session_id: agent.session_id.clone(),
            stopping_ms: vendetta_agents::agents::stopping::since(&process_key),
            created_ms: None,
            conversation_key,
            process_key,
            project,
            project_id: located.id,
            project_name,
            checkout: located.checkout,
            branch: located.branch,
            cwd: agent.cwd.clone(),
            pane: String::new(),
            window: String::new(),
            updated_ms: agent.updated_ms,
            detail: agent.detail.clone(),
            tmux_session_id: String::new(),
            tmux_session_name: String::new(),
            managed: false,
            launch_token: carried.profile,
            chat: carried.chat,
            server_key: identity.server.clone(),
            source: agent.source.clone(),
            question_pending: agent.question_pending,
            pane_index: 0,
            window_index: 0,
            window_name: String::new(),
            starting: discovery::starting(agent.updated_ms, &identity.start),
            bridge_stale_ms: agent.bridge_stale_ms,
            limit_resets_ms: agent.limit_resets_ms,
            auth_failed: agent.auth_failed,
            stale_build: vendetta_agents::agents::builds::stale(
                agent.provider.as_str(),
                &agent.cwd,
                &identity.executable,
            ),
            background: agent.background,
            turn_started_ms: agent.turn_started_ms,
            permission_mode: agent.permission_mode.clone(),
            choice_ms: agent.choice_ms,
            compacting_ms: agent.compacting_ms,
            saves_messages: !agent.session_id.is_empty()
                && vendetta_agents::agents::message_log::inbox::saves(agent.provider.as_str()),
            takes_given: !agent.session_id.is_empty()
                && vendetta_agents::agents::message_log::inbox::host_saves(agent.provider.as_str()),
        };
        if let Some(pane) = pane {
            described.project = pane.project().to_owned();
            described.cwd.clone_from(&pane.cwd);
            described.pane.clone_from(&pane.id);
            described.window.clone_from(&pane.window);
            described.tmux_session_id.clone_from(&pane.session);
            described.tmux_session_name.clone_from(&pane.session_name);
            described.managed = pane.managed_project.is_some();
            described.pane_index = pane.index;
            described.window_index = pane.window_index;
            described.window_name.clone_from(&pane.window_name);
        }
        described
    }

    pub(super) fn live_handle(&mut self, conversation: &str) -> Option<String> {
        self.live_agent(conversation).ok()?.map(|(id, _)| id)
    }

    /// The process of a conversation's live agent, if one runs.
    pub(super) fn live_pid(&mut self, conversation: &str) -> Option<u32> {
        self.live_agent(conversation).ok()?.map(|(_, pid)| pid)
    }

    /// The handle and process of a conversation's live agent: a handle this
    /// connection holds whose processes still run, else the agent a recent
    /// scan shows, else a fresh scan's. Never a whole listing: `agent_info`
    /// asks on every call. An error when that scan failed, so whether one runs
    /// is not known.
    pub(super) fn live_agent(&mut self, conversation: &str) -> Result<Option<(String, u32)>> {
        let key = |identity: &Identity| {
            conversation_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            )
        };
        let (panes, unplaced) = match self.recent_scan(recent_read()) {
            Some(scan) => (scan.panes.clone(), scan.unplaced.clone()),
            None => {
                let (_, panes) = self.snapshot()?;
                (panes, self.unplaced.clone())
            }
        };
        // A held handle only while a scan still shows it whole: after /clear
        // or /resume its process lives on under another session.
        let held = self.agents.iter().find(|(_, identity)| {
            key(identity) == conversation
                && Self::find(identity, &panes, &unplaced).is_ok_and(|found| found.is_some())
        });
        if let Some((id, identity)) = held {
            let found = (id.clone(), identity.pid);
            if self.still(&found.0).is_ok() {
                return Ok(Some(found));
            }
        }
        // Only the agents the key can name cost a read of their processes.
        let named = vendetta_protocol::conversation_identity(conversation);
        let pid = process_identity(conversation).map(|(_, _, pid, _)| pid);
        let may_be = |agent: &Agent| match named {
            Some((provider, session)) => {
                agent.provider.as_str() == provider && agent.session_id == session
            }
            None => pid == Some(agent.pid),
        };
        let found = panes
            .iter()
            .filter(|pane| !pane.dead)
            .flat_map(|pane| {
                pane.agents
                    .iter()
                    .filter(|agent| may_be(agent))
                    .map(move |agent| Self::identity(Some(pane), agent))
            })
            .filter(|identity| !identity.pane_start.is_empty())
            .chain(
                unplaced
                    .iter()
                    .filter(|found| may_be(&found.agent))
                    .map(|found| Self::identity(None, &found.agent)),
            )
            .find(|identity| !identity.start.is_empty() && key(identity) == conversation);
        Ok(found.map(|identity| {
            let pid = identity.pid;
            (self.handle(identity), pid)
        }))
    }

    pub(super) fn resolve(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        self.resolve_scan(id).map(|(pane, agent, _)| (pane, agent))
    }

    /// Runs a read that composes several listings (the overview)
    /// on one scan of /proc and the terminals instead of one per listing: the
    /// newest no older than `age`, or a fresh one. Never for a write: its
    /// guards scan freshly.
    /// Runs `read` on one scan of this moment, or the open scope's: a
    /// listing and what it adds, such as its sandboxes' attach panes, take
    /// one snapshot between them, not one each.
    pub(crate) fn one_moment<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> T {
        if self.scope.is_some() {
            return read(self);
        }
        self.one_scan(std::time::Duration::ZERO, read)
    }

    pub(super) fn one_scan<T>(
        &mut self,
        age: std::time::Duration,
        read: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let since = self
            .recent_scan(age)
            .map_or_else(std::time::Instant::now, |scan| scan.at);
        let outer = self.scope.replace(since);
        let result = read(self);
        self.scope = outer;
        result
    }

    /// [`Self::resolve`] for a read that checks the agent again with
    /// [`Self::still`] once it has read: the scan before it only picks the
    /// exact process to read, so one this connection took in the last
    /// [`RECENT_SCAN`] serves.
    pub(super) fn resolve_recent(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        if let Some(scan) = self.recent_scan(recent_read())
            && let Some((pane, agent)) = self.find_held(id, &scan.panes, &scan.unplaced)?
        {
            return Ok((pane, agent));
        }
        self.resolve(id)
    }

    /// The newest scan no older than `age` a read may reuse: this
    /// connection's, or the worker's when newer. Within a read's scope it
    /// stays the scope's, so every listing it composes is of one moment.
    /// On the coordinator's link, one younger than [`RELAYED_READ`] serves
    /// whatever but a launch changed since.
    pub(super) fn usable_scan(&self, scan: &Scan, age: std::time::Duration) -> bool {
        let age_of = scan.at.elapsed();
        (age_of < age
            && scan.generation == scan_generation()
            && Arc::ptr_eq(&scan.names, &vendetta_agents::agents::names::current()))
            || (self.coordinator_link
                && age_of < age.min(RELAYED_READ)
                && scan.launches == launch_generation())
    }

    pub(super) fn recent_scan(&mut self, age: std::time::Duration) -> Option<Arc<Scan>> {
        if self.adopts
            && self.scope.is_none()
            && let Some(scan) = self.shared.as_ref().and_then(SharedScan::latest)
            && self.recent.as_ref().is_none_or(|own| own.at < scan.at)
            && self.forgotten.is_none_or(|at| at < scan.at)
        {
            self.recent = Some(scan);
        }
        self.recent
            .clone()
            .filter(|scan| self.usable_scan(scan, age))
    }

    /// That the processes a read reached are still the agent's: its own and
    /// its pane's, by pid and start time, running the same executable. What
    /// a read returns is the owner's to see, never permission to write, so
    /// this stands in for a fresh scan after it; writes resolve freshly.
    pub(super) fn still(&self, id: &str) -> Result<()> {
        let identity = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?;
        let same = !identity.start.is_empty()
            && discovery::process_start(identity.pid) == identity.start
            && (identity.pane.is_empty()
                || (!identity.pane_start.is_empty()
                    && discovery::process_start(identity.pane_pid) == identity.pane_start))
            && vendetta_protocol_rt::process::executable(identity.pid).unwrap_or_default()
                == identity.executable;
        if !same {
            return Err(Stale.into());
        }
        Ok(())
    }

    /// The live agent of `expected` in a scan, if it shows it.
    pub(super) fn find(
        expected: &Identity,
        panes: &[Pane],
        unplaced: &[Discovered],
    ) -> Result<Option<(Option<Pane>, Agent)>> {
        let found = panes.iter().filter(|pane| !pane.dead).find_map(|pane| {
            pane.agents
                .iter()
                .find(|agent| Self::identity(Some(pane), agent) == *expected)
                .map(|agent| (pane.clone(), agent.clone()))
        });
        if let Some((pane, agent)) = found {
            ensure!(
                !expected.start.is_empty() && !expected.pane_start.is_empty(),
                "Agent process identity unavailable"
            );
            return Ok(Some((Some(pane), agent)));
        }
        if let Some(found) = unplaced
            .iter()
            .find(|found| Self::identity(None, &found.agent) == *expected)
        {
            ensure!(
                !expected.start.is_empty(),
                "Agent process identity unavailable"
            );
            return Ok(Some((None, found.agent.clone())));
        }
        Ok(None)
    }

    /// [`Self::find`] for the handle `id`, in the conversation its agent named
    /// since it was given.
    pub(super) fn find_held(
        &mut self,
        id: &str,
        panes: &[Pane],
        unplaced: &[Discovered],
    ) -> Result<Option<(Option<Pane>, Agent)>> {
        let mut expected = self
            .agents
            .get(id)
            .context("Unknown agent handle; call list_agents first")?
            .clone();
        if expected.session_id.is_empty() {
            let named = panes
                .iter()
                .filter(|pane| !pane.dead)
                .flat_map(|pane| pane.agents.iter().map(move |agent| (Some(pane), agent)))
                .chain(unplaced.iter().map(|found| (None, &found.agent)))
                .filter(|(_, agent)| agent.pid == expected.pid)
                .map(|(pane, agent)| Self::identity(pane, agent))
                .find(|named| named.unnamed() == expected);
            if let Some(named) = named
                && self.take_name(&named).is_some()
            {
                expected = named;
            }
        }
        Self::find(&expected, panes, unplaced)
    }

    /// Gives the handle its agent got before it had a conversation the first
    /// one it names. Not where this connection knew the process in a
    /// conversation: without one again (Codex after `/new`), any may be next.
    fn take_name(&mut self, named: &Identity) -> Option<String> {
        if named.session_id.is_empty()
            || self.agents.values().any(|held| {
                held.pid == named.pid && held.start == named.start && !held.session_id.is_empty()
            })
        {
            return None;
        }
        let id = self.agent_ids.remove(&named.unnamed())?;
        self.agent_ids.insert(named.clone(), id.clone());
        self.agents.insert(id.clone(), named.clone());
        // Looked for while it had no transcript.
        self.peeks.remove(&id);
        Some(id)
    }

    /// [`Self::resolve`], with the panes of the scan that found the agent.
    pub(super) fn resolve_scan(
        &mut self,
        id: &str,
    ) -> Result<(Option<Pane>, Agent, Arc<Vec<Pane>>)> {
        ensure!(
            self.agents.contains_key(id),
            "Unknown agent handle; call list_agents first"
        );
        let (_, panes) = self.snapshot()?;
        let unplaced = self.unplaced.clone();
        match self.find_held(id, &panes, &unplaced)? {
            Some((pane, agent)) => Ok((pane, agent, panes)),
            None => Err(Stale.into()),
        }
    }

    pub(super) fn conversation_of_process(
        &self,
        key: &str,
        wanted: impl Fn(&str) -> bool,
    ) -> Option<String> {
        self.agents.keys().find_map(|id| {
            let (conversation, process) = self.identity_keys(id).ok()?;
            (process == key && wanted(&conversation)).then_some(conversation)
        })
    }

    pub(super) fn identity_keys(&self, id: &str) -> Result<(String, String)> {
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        let provider = identity.provider.clone();
        Ok((
            vendetta_protocol::conversation_key(
                &identity.boot,
                &provider,
                identity.pid,
                &identity.start,
                &identity.session_id,
            ),
            process_key(&identity.boot, &provider, identity.pid, &identity.start),
        ))
    }
}
