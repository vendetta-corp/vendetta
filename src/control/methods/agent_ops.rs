//! Agent input preflight, guarded close/kill, idle-stop eligibility, and image sending.

use super::{
    Agent, Arc, Context, Control, Duration, Identity, Input, InputBlockReason, Pane, Path, PathBuf,
    Result, State, Terminal, ancestors, discovery, ensure, fs, history, io, process_key,
    recent_read, serialized_key,
};
use serde_json::{Value, json};
use vendetta_agents::agents::stopping;
use vendetta_harness::wire::Process;

/// How long a stop waits for the signalled agent to exit before it reports an
/// unconfirmed exit; `VENDETTA_TEST_CLOSE_EXIT_MS` in a test.
pub(super) const CLOSE_EXIT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a prompt waits for a native bridge that answers but cannot take it,
/// or does not answer; `VENDETTA_TEST_NATIVE_READY_MS` in a test.
const NATIVE_READY: Duration = Duration::from_secs(2);
/// How soon it asks the bridge again.
const NATIVE_AGAIN: Duration = Duration::from_millis(50);

/// How many agents whose terminals could not be read are remembered.
const MAX_UNREAD: usize = 256;

vendetta_instance::instance_local! {
    /// The agents, by PID and process start, whose terminals could not be
    /// read before typing, and why: each is logged once until it is read.
    static UNREAD: std::sync::Mutex<std::collections::HashMap<(u32, String), InputBlockReason>> =
        std::sync::Mutex::new(std::collections::HashMap::new());
}

/// Notes what reading an agent's terminal came to; whether it is `unread` for
/// a reason not noted before.
fn newly_unread(pid: u32, start: &str, unread: Option<InputBlockReason>) -> bool {
    let mut known = UNREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let agent = (pid, start.to_owned());
    let Some(reason) = unread else {
        known.remove(&agent);
        return false;
    };
    if known.len() >= MAX_UNREAD && !known.contains_key(&agent) {
        known.clear();
    }
    known.insert(agent, reason) != Some(reason)
}

/// Why the terminal of the agent `id` could not be read before input. Asked
/// again on every look at a message that waits, it is logged once.
fn unread(id: &str, pid: u32, start: &str, error: anyhow::Error) -> InputBlockReason {
    let said = format!("{error:#}");
    let why = InputBlockReason::from_error(error);
    if newly_unread(pid, start, Some(why)) {
        eprintln!("vendetta: reading the terminal of {id} before typing: {said}");
    }
    why
}

impl Control {
    pub(super) fn controllable(&mut self, id: &str) -> Result<(Option<Pane>, Agent)> {
        self.controllable_scan(id)
            .map(|(pane, agent, _)| (pane, agent))
    }

    /// [`Self::controllable`], with the panes of the scan that found the agent.
    pub(super) fn controllable_scan(
        &mut self,
        id: &str,
    ) -> Result<(Option<Pane>, Agent, Arc<Vec<Pane>>)> {
        self.controllable_from(id, false)
    }

    /// [`Self::controllable_scan`], from the newest scan of the last
    /// [`recent_read`] and the process table it read when `recent`: only for
    /// a status that every action then checks again freshly.
    pub(super) fn controllable_from(
        &mut self,
        id: &str,
        recent: bool,
    ) -> Result<(Option<Pane>, Agent, Arc<Vec<Pane>>)> {
        let scan = if recent {
            self.recent_scan(recent_read())
        } else {
            None
        };
        let reused = match scan {
            Some(scan) => {
                let expected = self
                    .agents
                    .get(id)
                    .context("Unknown agent handle; call list_agents first")?;
                Self::find(expected, &scan.panes, &scan.unplaced)?
                    .map(|(pane, agent)| (pane, agent, scan.panes.clone(), scan.processes.clone()))
            }
            _ => None,
        };
        let (pane, agent, panes, processes) = match reused {
            Some(found) => found,
            None => {
                let (pane, agent, panes) = self.resolve_scan(id)?;
                // Of the table, only the agent and the caller's ancestry are read.
                let mut processes = ancestors(self.caller());
                if let Some(info) = vendetta_protocol_rt::process::info(agent.pid) {
                    processes.insert(agent.pid, info);
                }
                (pane, agent, panes, std::sync::Arc::new(processes))
            }
        };
        ensure!(
            pane.as_ref().is_none_or(|pane| pane.agents.len() == 1),
            InputBlockReason::AmbiguousPane
        );
        ensure!(
            processes
                .get(&agent.pid)
                .is_some_and(|(_, name)| !vendetta_agents::terminals::terminal::is_shell(name)),
            "Agent has exited into a shell"
        );
        let mut parent = self.caller();
        let mut ancestry_complete = false;
        for _ in 0..128 {
            ensure!(
                parent != agent.pid && pane.as_ref().is_none_or(|pane| parent != pane.pid),
                InputBlockReason::OwnTerminal
            );
            if parent == 0 {
                ancestry_complete = true;
                break;
            }
            parent = processes
                .get(&parent)
                .context("Cannot establish control process ancestry")?
                .0;
        }
        ensure!(
            ancestry_complete,
            "Cannot establish control process ancestry"
        );
        ensure!(
            vendetta_protocol_rt::process::foreground(agent.pid)
                .context("The agent's process is gone")?,
            InputBlockReason::NotForeground
        );
        Ok((pane, agent, panes))
    }

    pub(super) fn writable(
        &mut self,
        id: &str,
        allow_running: bool,
    ) -> Result<(Option<Pane>, Agent)> {
        let (pane, agent) = self.controllable(id)?;
        ensure!(
            matches!(agent.state, State::Idle | State::Input | State::Limited)
                || (allow_running && agent.state == State::Running),
            if agent.state == State::Approval {
                InputBlockReason::Approval
            } else if discovery::conversation_unknown(agent.provider.as_str(), agent.pid) {
                InputBlockReason::ConversationUnknown
            } else {
                InputBlockReason::UnknownState
            }
        );
        Ok((pane, agent))
    }

    /// Where a prompt goes: `None` through the native bridge, else the pinned
    /// terminal. Slash commands belong to the provider's own input box.
    pub(super) fn prompt_preflight(
        &mut self,
        id: &str,
        allow_running: bool,
        command: bool,
    ) -> Result<Option<Box<dyn Input>>, InputBlockReason> {
        self.preflight_inner(id, allow_running, command, None)
    }

    /// As [`Self::prompt_preflight`], for a caller that will type into the
    /// pane: acquires its typing lock and clears any dismissible idle blocker
    /// first. A native bridge that cannot take a prompt this moment, its last
    /// one still settling as the turn already reads ended, or its helper just
    /// replaced, is asked again for a while before the prompt is refused.
    pub(super) fn typing_preflight(
        &mut self,
        id: &str,
        allow_running: bool,
        command: bool,
        typing_lock: &mut Option<vendetta_agents::agents::screen_input::TypingLock>,
    ) -> Result<Option<Box<dyn Input>>, InputBlockReason> {
        let deadline =
            std::time::Instant::now() + vendetta_protocol::timer("NATIVE_READY", NATIVE_READY);
        loop {
            let ready = self.preflight_inner(id, allow_running, command, Some(typing_lock));
            if !matches!(ready, Err(InputBlockReason::NativeInspection))
                || std::time::Instant::now() >= deadline
            {
                return ready;
            }
            self.await_native(id, allow_running, deadline)?;
        }
    }

    /// Until agent `id`'s native bridge takes a prompt or shows a question, or
    /// `deadline`: the bridge alone is asked, no scan between.
    fn await_native(
        &mut self,
        id: &str,
        allow_running: bool,
        deadline: std::time::Instant,
    ) -> Result<(), InputBlockReason> {
        let (_, agent) = self
            .writable(id, allow_running)
            .map_err(InputBlockReason::from_error)?;
        let start = self
            .agents
            .get(id)
            .ok_or(InputBlockReason::Unavailable)?
            .start
            .clone();
        let has_mod =
            vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod;
        while std::time::Instant::now() < deadline {
            std::thread::sleep(NATIVE_AGAIN);
            let settled = match vendetta_agents::agents::interactive::inspect(&agent, &start) {
                Ok(Some(inspection)) => {
                    !has_mod || inspection.can_submit == Some(true) || inspection.question.is_some()
                }
                // No bridge: its terminal takes the prompt, but a Mod's agent waits for one.
                Ok(None) => !has_mod,
                Err(_) => false,
            };
            if settled {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn preflight_inner(
        &mut self,
        id: &str,
        allow_running: bool,
        command: bool,
        typing_lock: Option<&mut Option<vendetta_agents::agents::screen_input::TypingLock>>,
    ) -> Result<Option<Box<dyn Input>>, InputBlockReason> {
        let (pane, agent) = self
            .writable(id, allow_running)
            .map_err(InputBlockReason::from_error)?;
        if agent.provider.as_str() == vendetta_base::harnesses::PROGRAM {
            return Err(InputBlockReason::StatusOnly);
        }
        if agent.question_pending {
            return Err(InputBlockReason::QuestionPending);
        }
        let start = self
            .agents
            .get(id)
            .ok_or(InputBlockReason::Unavailable)?
            .start
            .clone();
        let inspection = vendetta_agents::agents::interactive::inspect(&agent, &start)
            .map_err(|_| InputBlockReason::NativeInspection)?;
        if inspection
            .as_ref()
            .is_some_and(|inspection| inspection.question.is_some())
        {
            return Err(InputBlockReason::QuestionPending);
        }
        if let Some(inspection) = &inspection {
            match vendetta_agents::agents::dialogs::inspected(
                inspection,
                &agent,
                pane.as_ref(),
                &*self.terminals,
            ) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    newly_unread(agent.pid, &start, None);
                    return Err(InputBlockReason::TerminalPrompt);
                }
                // Its command may have asked, and nobody could look: even
                // native input waits until its screen, or its Mod, tells.
                Err(error) => return Err(unread(id, agent.pid, &start, error)),
            }
        }
        let has_mod =
            vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod;
        if has_mod
            && !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.can_submit == Some(true))
        {
            return Err(InputBlockReason::NativeInspection);
        }
        // Pin the terminal, then repeat identity, foreground and state guards.
        // Native bridges queue text themselves; other agents need a terminal.
        let native = has_mod
            || (!command
                && inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.text_supported));
        // A caller about to type holds the pane's typing lock before touching
        // or reading past any dismissible prompt blocker (agy's survey);
        // read-only callers ignore blockers that `clear_key` can dismiss
        // without pressing keys.
        let blocker = if self.goes_to_server(&agent, pane.as_ref(), command) {
            Ok(None)
        } else if !native && let Some(lock) = typing_lock {
            if let Some(pane) = &pane {
                vendetta_agents::agents::screen_input::ensure_pane_lock(lock, pane)
                    .map_err(|_| InputBlockReason::Busy)?;
            }
            vendetta_agents::agents::dialogs::clear_prompt(
                &agent,
                pane.as_ref(),
                &*self.terminals,
                Some(lock),
            )
            .map_err(|_| InputBlockReason::Busy)?;
            if lock
                .as_ref()
                .is_some_and(vendetta_agents::agents::screen_input::TypingLock::preempted)
            {
                return Err(InputBlockReason::Busy);
            }
            vendetta_agents::agents::dialogs::settled_hold(&agent, pane.as_ref(), &*self.terminals)
        } else if !native {
            vendetta_agents::agents::dialogs::settled_undismissible_hold(
                &agent,
                pane.as_ref(),
                &*self.terminals,
            )
        } else {
            Ok(None)
        };
        // Typed input with a picker or dialog on screen would go to it, the
        // Enter picking (Codex's model picker, omp's /tree), and so may input
        // typed while what is open there is not known; native input goes.
        let blocker = blocker.map_err(|error| unread(id, agent.pid, &start, error))?;
        if has_mod || !native {
            newly_unread(agent.pid, &start, None);
        }
        if let Some(held) = blocker {
            return Err(held);
        }
        let target = match &pane {
            _ if native => None,
            Some(pane) => Some(
                self.terminals
                    .pin(pane)
                    .map_err(|_| InputBlockReason::Unavailable)?,
            ),
            None => return Err(InputBlockReason::NoTerminal),
        };
        let (_, agent) = self
            .writable(id, allow_running)
            .map_err(InputBlockReason::from_error)?;
        if agent.question_pending {
            return Err(InputBlockReason::QuestionPending);
        }
        Ok(target)
    }

    /// Whether a message goes past what holds `agent`'s terminal, to the server
    /// that runs its conversation; a `command` is always typed.
    fn goes_to_server(&self, agent: &Agent, pane: Option<&Pane>, command: bool) -> bool {
        let provider = agent.provider.as_str();
        let held = || vendetta_agents::agents::dialogs::held(agent, pane, &*self.terminals);
        !command
            && vendetta_agents::agents::harness::capabilities(provider).terminal_holds
            && !matches!(held(), Ok(None))
            && matches!(
                discovery::still_shows(provider, agent.pid, &*self.terminals, &agent.session_id),
                Some(discovery::Runs::Shared { .. })
            )
    }

    pub(super) fn shutdown_target(
        &mut self,
        id: &str,
        guard_state: bool,
    ) -> Result<(Option<Pane>, Agent)> {
        if !guard_state {
            return self.controllable(id);
        }
        let (_, agent) = self.writable(id, true)?;
        ensure!(!agent.question_pending, InputBlockReason::QuestionPending);
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        let inspection = vendetta_agents::agents::interactive::inspect(&agent, start)?;
        ensure!(
            !inspection.is_some_and(|inspection| inspection.question.is_some()),
            InputBlockReason::QuestionPending
        );
        let (current_pane, current) = self.writable(id, true)?;
        ensure!(!current.question_pending, InputBlockReason::QuestionPending);
        // Inspection can involve provider IPC. Recheck state and exact identity
        // afterward, immediately before returning the shutdown target.
        Ok((current_pane, current))
    }

    pub(super) fn close_agent(
        &mut self,
        id: &str,
        guard_state: bool,
    ) -> Result<vendetta_protocol::rpc::agents::Closed> {
        use vendetta_protocol::rpc::agents::{Closed, EndedBy};
        let closed = |terminated: bool| Closed {
            id: id.to_owned(),
            terminated,
            ..Closed::default()
        };
        let rejected = || Closed {
            rejected: true,
            ..closed(false)
        };
        let (_, agent) = match self.shutdown_target(id, guard_state) {
            Ok(target) => target,
            Err(_) => return Ok(rejected()),
        };
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        if identity.executable.as_os_str().is_empty() {
            return Ok(rejected());
        }
        let key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        let stopped = Process {
            pid: identity.pid,
            start: identity.start.clone(),
        };
        let provider = identity.provider.clone();
        let process = match AgentProcess::pin(agent.pid) {
            Ok(process) => process,
            Err(_) => return Ok(rejected()),
        };
        // The pidfd pins a process, not its session or terminal. Refresh all
        // identity, ambiguity, ancestor and foreground checks after opening it.
        if self.shutdown_target(id, guard_state).is_err() {
            return Ok(rejected());
        }
        let idle = matches!(agent.state, State::Idle | State::Input | State::Limited)
            && agent.background.is_none();
        let terminals = self.terminals.clone();
        // Its conversation's work ends with it; not stopped after all, it is not stopping.
        let terminate = || {
            let ended = stopping::begin(&key, &provider, &stopped, &*terminals);
            let before = stopping::ended(&key);
            stopping::set_ended(&key, Some(EndedBy::Stopped));
            process.terminate().inspect_err(|_| {
                stopping::forget(&key);
                stopping::set_ended(&key, before);
            })?;
            anyhow::Ok(ended.and_then(|ended| ended.continues(idle)))
        };
        // A declared agent the owner stops is paused; nobody else stops one.
        let keys = self.identity_keys(id)?;
        let continues = if vendetta_agents::agents::bindings::is_declared(&keys.0, &keys.1) {
            // A schedule or a shell is no owner either.
            if !self.is_owner()? {
                return Ok(Closed {
                    reason: Some(
                        "declared: its project's vendetta.toml keeps it running; only the owner stops it"
                            .into(),
                    ),
                    ..rejected()
                });
            }
            let paused = vendetta_agents::agents::bindings::pause(&[&keys.0, &keys.1])?;
            // Not stopped after all: not paused either.
            terminate().inspect_err(|_| {
                let _ = vendetta_agents::agents::bindings::unpause(
                    &paused,
                    &[keys.0.clone(), keys.1.clone()],
                );
            })?
        } else {
            terminate()?
        }
        .map(str::to_owned);
        // Still running past the wait: it is stopping, and may be force stopped.
        if !process.exited(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))? {
            return Ok(Closed {
                stopping: true,
                continues,
                ..closed(false)
            });
        }
        stopping::forget(&key);
        Ok(Closed {
            continues,
            ..closed(true)
        })
    }

    /// Force stop: SIGKILL to the exact process a Stop did not end. Any other
    /// process, a new run of the conversation included, is refused.
    pub(super) fn kill_agent(
        &mut self,
        id: &str,
    ) -> Result<vendetta_protocol::rpc::agents::Killed> {
        use vendetta_protocol::rpc::agents::Killed;
        let rejected = |reason: &str| Killed {
            id: id.to_owned(),
            killed: false,
            rejected: true,
            reason: Some(reason.to_owned()),
        };
        let Ok((_, agent)) = self.controllable(id) else {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        };
        let identity = self.agents.get(id).context("Agent identity unavailable")?;
        let key = process_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
        );
        if identity.executable.as_os_str().is_empty()
            || agent.pid != identity.pid
            || stopping::since(&key).is_none()
        {
            return Ok(rejected(
                "not_stopping: Force stop ends only an agent a Stop did not end; stop it first.",
            ));
        }
        let Ok(process) = AgentProcess::pin(agent.pid) else {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        };
        // The pidfd pins a process: check that it is still the stopped one.
        if self.controllable(id).is_err() || stopping::since(&key).is_none() {
            return Ok(rejected(
                "It is no longer running; nothing was force stopped.",
            ));
        }
        process.kill()?;
        process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
        stopping::forget(&key);
        Ok(Killed {
            id: id.to_owned(),
            killed: true,
            ..Killed::default()
        })
    }

    /// Whether the agent may be stopped for inactivity, and its activity key.
    /// `recent` reuses the newest recent scan, for the status only:
    /// a stop checks again freshly, twice.
    pub(super) fn idle_target(
        &mut self,
        id: &str,
        recent: bool,
    ) -> Result<(history::Entry, String)> {
        let (pane, agent, panes) = self.controllable_from(id, recent)?;
        let pane = pane.context(InputBlockReason::NoTerminal)?;
        ensure!(pane.managed_project.is_some(), "unmanaged agent");
        ensure!(
            !vendetta_agents::agents::master_start::is_master(
                vendetta_agents::agents::master_start::project(self.terminals.socket())?,
                pane.project(),
                &agent.cwd,
            ),
            "protected master"
        );
        ensure!(
            vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).transcripts,
            "unsupported provider"
        );
        let identity = self
            .agents
            .get(id)
            .context("missing process identity")?
            .clone();
        let (state, question, stale) = idle_state(&agent, &identity.start);
        ensure!(
            matches!(state, State::Idle | State::Input),
            "agent is not safely idle"
        );
        ensure!(!question, "native question pending");
        ensure!(
            !identity.executable.as_os_str().is_empty(),
            "missing executable identity"
        );
        // The scan that found the agent also shows any other live process
        // of its conversation.
        ensure!(
            !panes
                .iter()
                .flat_map(|other| &other.agents)
                .chain(self.unplaced.iter().map(|found| &found.agent))
                .any(|other| other.pid != agent.pid
                    && other.provider == agent.provider
                    && other.session_id == agent.session_id),
            "conversation has multiple live processes"
        );
        let inspection =
            match vendetta_agents::agents::interactive::inspect(&agent, &identity.start) {
                Ok(inspection) => inspection,
                // A stale Mod's helper may be gone or hung: what it last knew stands in.
                Err(_) if stale => None,
                Err(error) => return Err(error),
            };
        ensure!(
            !inspection
                .as_ref()
                .is_some_and(|inspection| inspection.question.is_some()),
            "native question pending"
        );
        ensure!(
            !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod
                || stale
                || inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.can_submit == Some(true)),
            "native bridge is not ready"
        );
        self.composer_empty(&agent, &pane, stale)?;
        let mut entry = history::live_entry(Some(&pane), &agent, &identity.start)
            .context("missing exact history identity")?;
        let hint = history::session_file(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let file = vendetta_agents::agents::harness::resolve_session_file(
            &agent.provider,
            &agent.session_id,
            hint.as_deref(),
        )?
        .context("missing durable transcript")?;
        entry.session_file = file.to_str().context("non-UTF8 transcript")?.into();
        self.terminals.validate_idle_restore(
            &entry,
            identity.pane_pid,
            &identity.pane_start,
            false,
        )?;
        let key = self.idle_activity_key(&identity, &pane, &file)?;
        Ok((entry, key))
    }

    /// A bridged agent's composer shows no unsent text, which is activity;
    /// with its bridge stale, nothing else vouches that it shows at all.
    pub(super) fn composer_empty(&self, agent: &Agent, pane: &Pane, stale: bool) -> Result<()> {
        if !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod {
            return Ok(());
        }
        let composer = self.terminals.screen(pane).ok().and_then(|screen| {
            vendetta_agents::agents::harness_link::link(agent.provider.as_str())
                .ok()?
                .get()
                .composer(&screen.text)
                .ok()
                .flatten()
        });
        ensure!(composer != Some(true), "unsent text in its prompt");
        ensure!(!stale || composer == Some(false), "its prompt is not shown");
        Ok(())
    }

    pub(super) fn idle_activity_key(
        &self,
        identity: &Identity,
        pane: &Pane,
        path: &Path,
    ) -> Result<String> {
        // Typing, and who shows the pane: visibility is window/pane-local, so
        // an attached project shell must not hold its hidden background
        // agents, and a forgotten terminal showing an agent must not hold it
        // forever.
        let input = self
            .terminals
            .input_activity(&identity.server, &identity.pane, pane)?;
        // Clients take an activity key only on one line.
        ensure!(
            !input.contains(char::is_control),
            "its terminal's input record is not one line"
        );
        Ok(serialized_key(
            "idle-input",
            &[&idle_activity_key(identity, path)?, &input],
        ))
    }

    pub(super) fn idle_agent_status(
        &mut self,
        id: &str,
    ) -> vendetta_protocol::rpc::agents::IdleStatus {
        let (eligible, reason, activity_key) = match self.idle_target(id, true) {
            Ok((_, key)) => (true, "safely idle".to_owned(), key),
            Err(error) => (false, error.to_string(), String::new()),
        };
        vendetta_protocol::rpc::agents::IdleStatus {
            id: id.to_owned(),
            eligible,
            reason,
            activity_key,
        }
    }

    pub(super) fn close_idle_agent(
        &mut self,
        args: vendetta_protocol::rpc::agents::CloseIdleAgent,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        self.close_idle(args, false)
    }

    /// The project files' reconciler stops a declared agent its file lets
    /// stop while idle, behind every check `close_idle_agent` makes; it is
    /// marked idle-stopped before the signal, so it is not restarted.
    pub(crate) fn close_idle_declared(
        &mut self,
        id: &str,
        activity_key: &str,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        self.close_idle(
            vendetta_protocol::rpc::agents::CloseIdleAgent {
                id: id.to_owned(),
                activity_key: activity_key.to_owned(),
            },
            true,
        )
    }

    pub(super) fn close_idle(
        &mut self,
        args: vendetta_protocol::rpc::agents::CloseIdleAgent,
        declared_stop: bool,
    ) -> Result<vendetta_protocol::rpc::agents::ClosedIdle> {
        let id = &args.id;
        let closed = |terminated: bool| vendetta_protocol::rpc::agents::ClosedIdle {
            id: id.clone(),
            terminated,
            rejected: !terminated,
        };
        let rejected = || closed(false);
        // Its project file keeps it running: stopping it idle would only
        // restart it, unless the file lets it stop and the reconciler does.
        let declared = self
            .identity_keys(id)
            .ok()
            .filter(|(conversation, process)| {
                vendetta_agents::agents::bindings::is_declared(conversation, process)
            });
        if declared.is_some() != declared_stop {
            return Ok(rejected());
        }
        let Ok((entry, key)) = self.idle_target(id, false) else {
            return Ok(rejected());
        };
        if key != args.activity_key {
            return Ok(rejected());
        }
        let Ok(process) = AgentProcess::pin(entry.pid) else {
            return Ok(rejected());
        };
        let identity = self.agents.get(id).context("missing identity")?;
        if self
            .terminals
            .validate_idle_restore(&entry, identity.pane_pid, &identity.pane_start, true)
            .is_err()
        {
            return Ok(rejected());
        }
        // A persistence failure is a definite rejection, never a stop attempt.
        if history::save_before_idle_stop(&entry).is_err() {
            return Ok(rejected());
        }
        let Ok((current, key)) = self.idle_target(id, false) else {
            return Ok(rejected());
        };
        if key != args.activity_key || current.agent_key() != entry.agent_key() {
            return Ok(rejected());
        }
        let Ok((_, inspected)) = self.controllable(id) else {
            return Ok(rejected());
        };
        let start = &self.agents.get(id).context("missing identity")?.start;
        let (_, _, stale) = idle_state(&inspected, start);
        match vendetta_agents::agents::interactive::inspect(&inspected, start) {
            Ok(Some(inspection))
                if inspection.question.is_some()
                    || (vendetta_agents::agents::harness::capabilities(
                        inspected.provider.as_str(),
                    )
                    .has_mod
                        && !stale
                        && inspection.can_submit != Some(true)) =>
            {
                return Ok(rejected());
            }
            Ok(None)
                if vendetta_agents::agents::harness::capabilities(inspected.provider.as_str())
                    .has_mod
                    && !stale =>
            {
                return Ok(rejected());
            }
            Err(_) if !stale => return Ok(rejected()),
            _ => {}
        }
        // Refresh after native IPC and transcript/profile I/O, then check the
        // revision one final time immediately before the exact pidfd signal.
        let Ok((Some(pane), agent)) = self.controllable(id) else {
            return Ok(rejected());
        };
        let identity = self.agents.get(id).context("missing identity")?;
        let stopped = Process {
            pid: identity.pid,
            start: identity.start.clone(),
        };
        let stop = process_key(
            &identity.boot,
            &identity.provider,
            stopped.pid,
            &stopped.start,
        );
        let (state, question, stale) = idle_state(&agent, &stopped.start);
        if pane.managed_project.is_none()
            || !matches!(state, State::Idle | State::Input)
            || question
            || self.composer_empty(&agent, &pane, stale).is_err()
            || self
                .idle_activity_key(
                    self.agents.get(id).context("missing identity")?,
                    &pane,
                    Path::new(&current.session_file),
                )
                .ok()
                .as_deref()
                != Some(args.activity_key.as_str())
        {
            return Ok(rejected());
        }
        let marked = match &declared {
            Some((conversation, process)) => {
                let marked =
                    vendetta_agents::agents::bindings::idle_stopping(&[conversation, process])?;
                if marked.is_empty() {
                    return Ok(rejected());
                }
                marked
            }
            None => Vec::new(),
        };
        stopping::begin(&stop, agent.provider.as_str(), &stopped, &*self.terminals);
        if let Err(error) = process.terminate() {
            stopping::forget(&stop);
            let _ = vendetta_agents::agents::bindings::idle_unstop(&marked);
            return Err(error);
        }
        process.wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))?;
        Ok(closed(true))
    }

    /// Sends `images` with the words `text`, as `prompt_lines` writes them
    /// unless they are already (`as_written`).
    pub(crate) fn send_image(
        &mut self,
        id: &str,
        images: &[vendetta_media::Image],
        text: &str,
    ) -> Result<Value> {
        let receipt = |submitted: bool| {
            serde_json::to_value(vendetta_protocol::rpc::plugins::Receipt {
                id: id.to_owned(),
                submitted,
                completed: submitted.then_some(false),
                rejected: !submitted,
                ..Default::default()
            })
        };
        let (_, agent) = match self.writable(id, true) {
            Ok(target) => target,
            Err(_) => return Ok(receipt(false)?),
        };
        if agent.question_pending || text.len() > 64 * 1024 {
            return Ok(receipt(false)?);
        }
        let written = if self.already_written() {
            text.to_owned()
        } else {
            vendetta_protocol::prompt_lines::written(&self.prompt_origin(None)?, text)
        };
        let text = written.as_str();
        // A provider with no native images gets them as files written here,
        // as a messaging plugin on this machine writes them: whoever sent the
        // bytes (a sandbox's host, another worker, the coordinator's app) has
        // no path on this disk.
        if !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).native_images {
            let prompt = vendetta_people::people::sandboxes::inside::photo_prompt(images, text)?;
            let before = std::mem::replace(&mut self.as_written, true);
            let sent = self.call("send_message", json!({"id": id, "text": prompt}));
            self.as_written = before;
            return sent;
        }
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        match vendetta_agents::agents::interactive::send_image(&agent, start, images, text) {
            Ok(()) => {
                self.prompted(id, None);
                if !text.trim().is_empty() {
                    let named = self.naming_for(id, text);
                    self.named(named, agent.provider.as_str());
                }
                Ok(receipt(true)?)
            }
            Err(error) if vendetta_agents::agents::interactive::rejected(&error) => {
                Ok(receipt(false)?)
            }
            Err(error) => Err(error),
        }
    }
}

pub(super) fn idle_activity_key(identity: &Identity, path: &Path) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path)?;
    ensure!(metadata.is_file(), "transcript is not a regular file");
    // Provider transcripts record actual turns/tool transitions by appending.
    // Status polling and hook heartbeats do not write them, and an idle
    // harness may re-stamp its transcript's mtime, so only identity and length count.
    Ok(serialized_key(
        "idle-activity",
        &[
            &process_key(
                &identity.boot,
                &identity.provider,
                identity.pid,
                &identity.start,
            ),
            &identity.session_id,
            path.to_str().context("non-UTF8 transcript")?,
            &format!(
                "{}:{}:{}",
                metadata.dev(),
                metadata.ino(),
                activity_len_cached(
                    &identity.provider,
                    path,
                    (metadata.dev(), metadata.ino()),
                    metadata.len()
                )?
            ),
        ],
    ))
}

/// [`activity_len`], read once per transcript length: a transcript only
/// grows, so the same file at the same length gives the same answer.
pub(super) fn activity_len_cached(
    provider: &str,
    path: &Path,
    file: (u64, u64),
    len: u64,
) -> Result<u64> {
    if !idle_bookkeeping(provider) {
        return activity_len(provider, path, len);
    }
    type Read = std::collections::HashMap<PathBuf, ((u64, u64), u64, u64)>;
    vendetta_instance::instance_local! {
        static READ: std::sync::Mutex<Option<Read>> = std::sync::Mutex::new(None);
    }
    if let Some(&(known, at, through)) = READ
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|read| read.get(path))
        && known == file
        && at == len
    {
        return Ok(through);
    }
    let through = activity_len(provider, path, len)?;
    let mut read = READ.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let read = read.get_or_insert_with(std::collections::HashMap::new);
    // Bounded: transcripts no longer asked about are forgotten all at once.
    if read.len() >= 1024 {
        read.clear();
    }
    read.insert(path.to_path_buf(), (file, len, through));
    Ok(through)
}

/// The state an idle stop judges `agent` by, whether it asks, and whether its
/// native bridge went stale: an unknown agent whose bridge stopped reporting
/// is judged by the state it last knew.
pub(super) fn idle_state(agent: &Agent, start: &str) -> (State, bool, bool) {
    if vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).has_mod
        && agent.state == State::Unknown
        && agent.bridge_stale_ms.is_some()
        && let Some(stale) =
            vendetta_agents::agents::native::stale(&agent.provider, agent.pid, start)
        && stale.session_id == agent.session_id
    {
        return (stale.state, stale.question, true);
    }
    (agent.state, agent.question_pending, false)
}

pub(super) fn idle_bookkeeping(provider: &str) -> bool {
    vendetta_agents::agents::harness::capabilities(provider).idle_bookkeeping
}

/// The transcript length through its last turn record. Idle, some providers
/// append untimed bookkeeping (artifact ledgers, titles, latches) that is not
/// activity.
pub(super) fn activity_len(provider: &str, path: &Path, len: u64) -> Result<u64> {
    use std::io::{Read, Seek, SeekFrom};
    const SCAN: u64 = 1 << 20;
    if !idle_bookkeeping(provider) {
        return Ok(len);
    }
    let start = len.saturating_sub(SCAN);
    let mut tail = Vec::new();
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    file.take(len - start).read_to_end(&mut tail)?;
    // A partly written record may be a turn.
    if !tail.ends_with(b"\n") {
        return Ok(len);
    }
    let mut end = tail.len();
    for line in tail[..end - 1].rsplit(|byte| *byte == b'\n') {
        let first = end - line.len() - 1 == 0 && start > 0;
        let untimed = !first
            && serde_json::from_slice::<Value>(line)
                .is_ok_and(|record| record.is_object() && record.get("timestamp").is_none());
        if !untimed {
            return Ok(start + end as u64);
        }
        end -= line.len() + 1;
    }
    Ok(start + end as u64)
}

pub(super) struct AgentProcess(vendetta_protocol_rt::process::Pinned);

impl AgentProcess {
    pub(super) fn pin(pid: u32) -> io::Result<Self> {
        vendetta_protocol_rt::process::Pinned::pin(pid).map(Self)
    }

    pub(super) fn terminate(&self) -> Result<()> {
        // SIGTERM targets only the pinned process, never the terminal's
        // process group. Do not retry even if the call reports an interruption.
        self.0
            .terminate()
            .context("Agent termination failed; outcome is uncertain, do not retry")
    }

    pub(super) fn kill(&self) -> Result<()> {
        // Only the pinned process; never retried.
        self.0
            .kill()
            .context("Agent force stop failed; outcome is uncertain, do not retry")
    }

    /// Whether it exited within `timeout`.
    pub(super) fn exited(&self, timeout: Duration) -> Result<bool> {
        self.0
            .wait(timeout)
            .context("Agent exit could not be observed; outcome is uncertain, do not retry")
    }

    pub(super) fn wait_for_exit(&self, timeout: Duration) -> Result<()> {
        let exited = self
            .0
            .wait(timeout)
            .context("Agent exit could not be observed; outcome is uncertain, do not retry")?;
        ensure!(
            exited,
            "Agent exit was not confirmed before the deadline; outcome is uncertain, do not retry"
        );
        Ok(())
    }
}

#[cfg(test)]
mod unread_tests {
    use super::*;

    #[test]
    fn a_terminal_that_stays_unread_is_noted_once_until_it_is_read() {
        let _instance = vendetta_instance::Instance::new("unread-noted").enter();
        let (screen, harness) = (
            Some(InputBlockReason::ScreenUnread),
            Some(InputBlockReason::HarnessUnavailable),
        );
        assert!(newly_unread(7, "1", screen));
        assert!(!newly_unread(7, "1", screen));
        assert!(newly_unread(8, "1", screen), "another agent's own");
        assert!(newly_unread(7, "1", harness), "for another reason");
        assert!(!newly_unread(7, "1", None));
        assert!(newly_unread(7, "1", screen), "again, once it was read");
    }
}
