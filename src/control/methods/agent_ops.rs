//! Agent input preflight, guarded close/kill, idle-stop eligibility, and image sending.

use super::{
    Agent, Arc, Context, Control, Duration, Identity, Input, InputBlockReason, Pane, Path, PathBuf,
    Result, State, Terminal, ancestors, discovery, ensure, fs, history, io, process_key,
    recent_read, serialized_key,
};
use serde_json::{Value, json};
use vendetta_agents::agents::{
    message_log::{Sending, inbox},
    stopping,
};
use vendetta_harness::wire::Process;

/// How long a stop waits for the signalled agent to exit before it reports an
/// unconfirmed exit; `VENDETTA_TEST_CLOSE_EXIT_MS` in a test.
pub(super) const CLOSE_EXIT: std::time::Duration = std::time::Duration::from_secs(5);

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
            Some(scan) => self
                .find_held(id, &scan.panes, &scan.unplaced)?
                .map(|(pane, agent)| {
                    // Of the same moment as the panes: a caller reads both.
                    self.unplaced = scan.unplaced.clone();
                    (pane, agent, scan.panes.clone(), scan.processes.clone())
                }),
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
            agent.headless
                || vendetta_protocol_rt::process::foreground(agent.pid)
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
    /// first.
    pub(super) fn typing_preflight(
        &mut self,
        id: &str,
        allow_running: bool,
        command: bool,
        typing_lock: &mut Option<vendetta_agents::agents::screen_input::TypingLock>,
    ) -> Result<Option<Box<dyn Input>>, InputBlockReason> {
        self.preflight_inner(id, allow_running, command, Some(typing_lock))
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
        let has_mod = vendetta_agents::agents::harness::of(&agent).has_mod;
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
            && vendetta_agents::agents::harness::of(agent).terminal_holds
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

    /// Stops the agent `id`; with `conversation`, only while it runs that one.
    pub(super) fn close_agent(
        &mut self,
        id: &str,
        guard_state: bool,
        conversation: Option<&str>,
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
        let keys = self.identity_keys(id)?;
        // A handle follows its agent into its first conversation.
        if conversation.is_some_and(|only| only != keys.0) {
            return Ok(rejected());
        }
        // Its conversation's work ends with it; not stopped after all, it is not stopping.
        let terminate = || {
            let ended = stopping::begin(&key, &provider, &stopped, &*terminals);
            let before = stopping::ended(&key);
            stopping::set_ended(&key, Some(EndedBy::Stopped));
            let noted = stopping::set_closed(&keys.0, &key);
            process.terminate().inspect_err(|_| {
                if noted {
                    stopping::unset_closed(&keys.0, &key);
                }
                stopping::forget(&key);
                stopping::set_ended(&key, before);
            })?;
            anyhow::Ok(ended.and_then(|ended| ended.continues(idle)))
        };
        // An agent this worker's file declares is paused at once, whoever stops
        // it; one another's does, once that finds it closed.
        let continues = if vendetta_agents::agents::bindings::declared_here(&keys.0, &keys.1) {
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
        super::conversation::inbox::stopped(self, &keys.0);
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

    /// Whether live agent `id` is safely idle right now for a `when_done` move, judged by the same
    /// rules as `restart.rs`, `idle_target`, and `shutdown_target`: `None` if safely idle,
    /// `Some(Background)` if background work runs after a turn, `Some(Turn)` if in a turn,
    /// compacting, question, approval, open dialog, starting, `Unknown`, or anything unclear.
    pub(super) fn idle_for_move(
        &mut self,
        id: &str,
    ) -> Result<Option<vendetta_protocol::rpc::homes::MoveWaiting>> {
        use vendetta_protocol::rpc::homes::MoveWaiting;
        let Ok((pane, agent)) = self.controllable(id) else {
            return Ok(Some(MoveWaiting::Turn));
        };
        let Some(identity) = self.agents.get(id).cloned() else {
            return Ok(Some(MoveWaiting::Turn));
        };
        if identity.executable.as_os_str().is_empty()
            || agent.session_id.is_empty()
            || agent.state == State::Unknown
            || agent.compacting_ms.is_some()
        {
            return Ok(Some(MoveWaiting::Turn));
        }
        let (state, question, _stale) = idle_state(&agent, &identity.start);
        if question {
            return Ok(Some(MoveWaiting::Turn));
        }
        if matches!(state, State::Approval | State::Unknown)
            || (state == State::Running && agent.background.is_none())
        {
            return Ok(Some(MoveWaiting::Turn));
        }
        let has_mod = vendetta_agents::agents::harness::of(&agent).has_mod;
        let mut found_background = false;
        let inspection =
            match vendetta_agents::agents::interactive::inspect(&agent, &identity.start) {
                Ok(Some(insp)) => {
                    if insp.question.is_some() || (has_mod && insp.can_submit != Some(true)) {
                        return Ok(Some(MoveWaiting::Turn));
                    }
                    if insp.goes_on {
                        found_background = true;
                    }
                    Some(insp)
                }
                Ok(None) => {
                    if has_mod || agent.headless {
                        return Ok(Some(MoveWaiting::Turn));
                    }
                    None
                }
                Err(_) => return Ok(Some(MoveWaiting::Turn)),
            };
        if let Some(insp) = &inspection {
            match vendetta_agents::agents::dialogs::inspected(
                insp,
                &agent,
                pane.as_ref(),
                &*self.terminals,
            ) {
                Ok(None) => {}
                Ok(Some(_)) | Err(_) => return Ok(Some(MoveWaiting::Turn)),
            }
        }
        if !agent.headless
            && pane.is_some()
            && !matches!(
                vendetta_agents::agents::dialogs::settled_undismissible_hold(
                    &agent,
                    pane.as_ref(),
                    &*self.terminals,
                ),
                Ok(None)
            )
        {
            return Ok(Some(MoveWaiting::Turn));
        }
        // `inspect` and dialog reads can involve provider IPC (up to 10 s): re-read the agent
        // afterward, as `shutdown_target` does, so a turn that began meanwhile is never ended.
        let Ok((_, current)) = self.controllable(id) else {
            return Ok(Some(MoveWaiting::Turn));
        };
        if current.state == State::Unknown || current.compacting_ms.is_some() {
            return Ok(Some(MoveWaiting::Turn));
        }
        let (state, question, _stale) = idle_state(&current, &identity.start);
        if question {
            return Ok(Some(MoveWaiting::Turn));
        }
        match state {
            State::Idle | State::Input | State::Limited => {
                if current.background.is_some() || found_background {
                    Ok(Some(MoveWaiting::Background))
                } else {
                    Ok(None)
                }
            }
            State::Running => {
                if current.background.is_some() {
                    Ok(Some(MoveWaiting::Background))
                } else {
                    Ok(Some(MoveWaiting::Turn))
                }
            }
            State::Approval | State::Unknown => Ok(Some(MoveWaiting::Turn)),
        }
    }

    /// Stops agent `id` for a move of `conversation`. Never takes back waiting or queued inbox
    /// messages. When `!now`, verifies the agent is safely idle both before and after pinning its
    /// process; never falls back to an unguarded stop.
    pub(super) fn close_agent_for_move(
        &mut self,
        id: &str,
        conversation: &str,
        now: bool,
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
        let _claim = super::conversation::inbox::Claim::of_restart(conversation);
        if !now && self.idle_for_move(id)?.is_some() {
            return Ok(rejected());
        }
        let Ok((_, agent)) = self.controllable(id) else {
            return Ok(rejected());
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
        // Recheck identity and (when `!now`) idle state after pinning the process.
        if now {
            if self.controllable(id).is_err() {
                return Ok(rejected());
            }
        } else if self.idle_for_move(id)?.is_some() {
            return Ok(rejected());
        }
        let idle = matches!(agent.state, State::Idle | State::Input | State::Limited)
            && agent.background.is_none();
        let terminals = self.terminals.clone();
        let keys = self.identity_keys(id)?;
        if keys.0 != conversation {
            return Ok(rejected());
        }
        // `--now` withdraws prompts the bridge still holds so they return to the inbox and are
        // handed on to the new computer, as `restart.rs` does.
        if now {
            let (resend, _waiting) = match self.withdraw_for_restart(id, None) {
                Ok(withdrawn) => withdrawn,
                Err(_) => return Ok(rejected()),
            };
            for prompt in resend {
                match self.send_as(id, &prompt.text, prompt.origin) {
                    Ok(sent) if sent["submitted"] == true => {}
                    Ok(sent) => eprintln!(
                        "Moving chats: a message to {id} not sent again: {}",
                        vendetta_protocol::InputBlockReason::told(&sent).unwrap_or("refused")
                    ),
                    Err(error) => {
                        eprintln!("Moving chats: a message to {id} not sent again: {error:#}")
                    }
                }
            }
        }
        let terminate = || {
            let ended = stopping::begin(&key, &provider, &stopped, &*terminals);
            let before = stopping::ended(&key);
            stopping::set_ended(&key, Some(EndedBy::Stopped));
            let noted = stopping::set_closed(&keys.0, &key);
            process.terminate().inspect_err(|_| {
                if noted {
                    stopping::unset_closed(&keys.0, &key);
                }
                stopping::forget(&key);
                stopping::set_ended(&key, before);
            })?;
            anyhow::Ok(ended.and_then(|ended| ended.continues(idle)))
        };
        let continues = if vendetta_agents::agents::bindings::declared_here(&keys.0, &keys.1) {
            let paused = vendetta_agents::agents::bindings::pause(&[&keys.0, &keys.1])?;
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
        // Never call `inbox::stopped`: a stop for a move takes no waiting or queued messages back.
        // Mark waiting messages with `starts` so giving up the move later resumes the agent here.
        super::conversation::inbox::moving_stopped(&keys.0, &key);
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
        remote: RemoteTeamCheck,
    ) -> Result<(history::Entry, String)> {
        let (pane, agent, panes) = self.controllable_from(id, recent)?;
        // One without a terminal is always Vendetta's, and never the Master.
        ensure!(
            agent.headless || pane.is_some(),
            InputBlockReason::NoTerminal
        );
        if let Some(pane) = &pane {
            ensure!(pane.managed_project.is_some(), "unmanaged agent");
            ensure!(
                !vendetta_agents::agents::master_start::is_master(
                    vendetta_agents::agents::master_start::project(self.terminals.socket())?,
                    pane.project(),
                    &agent.cwd,
                ),
                "protected master"
            );
        }
        ensure!(
            vendetta_agents::agents::harness::of(&agent).transcripts,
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
            !vendetta_agents::agents::harness::of(&agent).has_mod
                || stale
                || inspection
                    .as_ref()
                    .is_some_and(|inspection| inspection.can_submit == Some(true)),
            "native bridge is not ready"
        );
        ensure!(
            !inspection.is_some_and(|inspection| inspection.goes_on),
            "something it started goes on"
        );
        let conversation = vendetta_protocol::conversation_key(
            &identity.boot,
            &identity.provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        );
        let teams = vendetta_agents::agents::teams::current();
        if teams.is_manager(&conversation) {
            let mut working: std::collections::HashSet<String> = panes
                .iter()
                .filter(|other| !other.dead)
                .flat_map(|other| &other.agents)
                .chain(self.unplaced.iter().map(|found| &found.agent))
                .filter_map(|other| {
                    let start = discovery::process_start(other.pid);
                    if start.is_empty() {
                        return None;
                    }
                    local_working_keys(&identity.boot, other, &start)
                })
                .flatten()
                .collect();
            ensure!(
                !teams.tree_works(&conversation, &working),
                "its team is working"
            );
            let descendants = teams.descendants(&conversation);
            if descendants
                .iter()
                .any(|key| vendetta_protocol::sandbox_identity(key).is_some())
            {
                working.extend(vendetta_people::people::sandboxes::route::working_sandbox_agents());
                ensure!(
                    !teams.tree_works(&conversation, &working),
                    "its team is working"
                );
            }
            let needed_workers: std::collections::HashSet<String> = descendants
                .iter()
                .filter_map(|key| {
                    vendetta_protocol::worker_identity(key).map(|(worker, _)| worker.to_owned())
                })
                .collect();
            if !needed_workers.is_empty() {
                let remote_working =
                    remote_team_working(remote, &needed_workers).context("its team is working")?;
                working.extend(remote_working);
                ensure!(
                    !teams.tree_works(&conversation, &working),
                    "its team is working"
                );
            }
        }
        // Its keeper tells what else would show on a screen: a stale one can't.
        ensure!(!(stale && agent.headless), "native bridge is not ready");
        if let Some(pane) = &pane {
            self.composer_empty(&agent, pane, stale)?;
        }
        let mut entry = history::live_entry(pane.as_ref(), &agent, &identity.start)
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
        vendetta_agents::agents::harness::at_home(&mut entry)?;
        self.terminals.validate_idle_restore(
            &entry,
            identity.pane_pid,
            &identity.pane_start,
            false,
        )?;
        let key = self.idle_activity_key(&identity, pane.as_ref(), &file)?;
        Ok((entry, key))
    }

    /// A bridged agent's composer shows no unsent text, which is activity;
    /// with its bridge stale, nothing else vouches that it shows at all.
    pub(super) fn composer_empty(&self, agent: &Agent, pane: &Pane, stale: bool) -> Result<()> {
        let its = vendetta_agents::agents::harness::of(agent);
        if !its.has_mod && !its.restarts_unknown {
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
        pane: Option<&Pane>,
        path: &Path,
    ) -> Result<String> {
        // Typing, and who shows the pane: visibility is window/pane-local, so
        // an attached project shell must not hold its hidden background
        // agents, and a forgotten terminal showing an agent must not hold it
        // forever.
        let input = match pane {
            Some(pane) => {
                (self.terminals).input_activity(&identity.server, &identity.pane, pane)?
            }
            None => String::new(),
        };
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
        let (eligible, reason, activity_key) =
            match self.idle_target(id, true, RemoteTeamCheck::Cached) {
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
        // First pass checks local state and activity_key without a live fleet RPC;
        // the second pass asks the fleet live once right before stopping.
        let Ok((entry, key)) = self.idle_target(id, false, RemoteTeamCheck::Skip) else {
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
        // No message given until the claim began a turn, by the checks below, and none is given after.
        let (conversation, _) = self.identity_keys(id)?;
        let Some(_claim) = super::conversation::inbox::Claim::of_restart(&conversation) else {
            return Ok(rejected());
        };
        let Ok((current, key)) = self.idle_target(id, false, RemoteTeamCheck::Live) else {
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
                    || inspection.goes_on
                    || (vendetta_agents::agents::harness::of(&inspected).has_mod
                        && !stale
                        && inspection.can_submit != Some(true)) =>
            {
                return Ok(rejected());
            }
            Ok(None) if vendetta_agents::agents::harness::of(&inspected).has_mod && !stale => {
                return Ok(rejected());
            }
            Err(_) if !stale => return Ok(rejected()),
            _ => {}
        }
        // Its keeper alone tells what else goes on.
        if stale && inspected.headless {
            return Ok(rejected());
        }
        // Refresh after native IPC and transcript/profile I/O, then check the
        // revision one final time immediately before the exact pidfd signal.
        let Ok((pane, agent)) = self.controllable(id) else {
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
        let unfit = |pane: &Pane| {
            pane.managed_project.is_none() || self.composer_empty(&agent, pane, stale).is_err()
        };
        if pane.as_ref().map_or(!agent.headless || stale, unfit)
            || !matches!(state, State::Idle | State::Input)
            || question
            || self
                .idle_activity_key(
                    self.agents.get(id).context("missing identity")?,
                    pane.as_ref(),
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
        stopping::set_rested(&stop, true);
        if let Err(error) = process.terminate() {
            stopping::forget(&stop);
            stopping::set_rested(&stop, false);
            let _ = vendetta_agents::agents::bindings::idle_unstop(&marked);
            return Err(error);
        }
        process
            .wait_for_exit(vendetta_protocol::deadline("CLOSE_EXIT", CLOSE_EXIT))
            // It may run on, and lose a later turn.
            .inspect_err(|_| stopping::set_rested(&stop, false))?;
        Ok(closed(true))
    }

    /// Sends `text` with `images` written here as private files it names.
    fn send_photo_files(
        &mut self,
        id: &str,
        images: &[vendetta_media::Image],
        text: &str,
        request: Option<&str>,
    ) -> Result<Value> {
        // The words are written first, and the files named after them.
        let origin = self.prompt_origin(None)?;
        let written = match self.already_written() {
            true => text.to_owned(),
            false => vendetta_protocol::prompt_lines::written(&origin, text),
        };
        let (text, files) =
            vendetta_people::people::sandboxes::inside::photo_prompt(images, &written)?;
        let before = std::mem::replace(&mut self.as_written, true);
        let sent = self.call(
            "send_message",
            json!({"id": id, "text": text, "files": files, "request": request}),
        );
        self.as_written = before;
        sent
    }

    /// Sends `images` with the words `text`, as `prompt_lines` writes them
    /// unless they are already (`as_written`). `request` is the message's own id.
    pub(crate) fn send_image(
        &mut self,
        id: &str,
        images: &[vendetta_media::Image],
        text: &str,
        request: Option<&str>,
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
        // Its agent's messages are saved, or this one was before: whatever the agent does, it waits.
        let saves = self.agents.get(id).is_some_and(|identity| {
            !identity.session_id.is_empty() && inbox::saves(identity.can())
        });
        if saves || request.is_some_and(|request| matches!(inbox::find(request), Ok(Some(_)))) {
            return self.send_photo_files(id, images, text, request);
        }
        let (_, agent) = match self.writable(id, true) {
            Ok(target) => target,
            Err(_) => return Ok(receipt(false)?),
        };
        if agent.question_pending || text.len() > 64 * 1024 {
            return Ok(receipt(false)?);
        }
        let origin = self.prompt_origin(None)?;
        let written = if self.already_written() {
            text.to_owned()
        } else {
            vendetta_protocol::prompt_lines::written(&origin, text)
        };
        let (words, text) = (text, written.as_str());
        // A provider with no native images gets them as files written here,
        // as a messaging plugin on this machine writes them: whoever sent the
        // bytes (a sandbox's host, another worker, the coordinator's app) has
        // no path on this disk.
        if !vendetta_agents::agents::harness::of(&agent).native_images {
            return self.send_photo_files(id, images, words, request);
        }
        let start = &self
            .agents
            .get(id)
            .context("Agent identity unavailable")?
            .start;
        let mut message = Sending::of(request.map(str::to_owned));
        message.from(&origin);
        let sent = vendetta_agents::agents::interactive::send_image(
            &agent,
            start,
            images,
            text,
            &mut message,
        );
        match sent {
            Ok(()) => {
                self.prompted(id, None);
                if !text.trim().is_empty() {
                    let named = self.naming_for(id, text);
                    self.named(named, agent.provider.as_str());
                }
                let mut sent = receipt(true)?;
                if let Some(row) = message.row() {
                    sent["row"] = serde_json::to_value(row)?;
                }
                Ok(sent)
            }
            Err(error)
                if vendetta_agents::agents::interactive::rejected(&error)
                    || error.downcast_ref() == Some(&InputBlockReason::TerminalDraft) =>
            {
                Ok(receipt(false)?)
            }
            Err(error) if vendetta_agents::agents::interactive::never_went(&error) => Err(error),
            // Written, and no answer says that it was not taken.
            Err(error) => Err(error.context(vendetta_protocol_rt::Uncertain(
                "The agent may have the message".into(),
            ))),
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
    if vendetta_agents::agents::harness::of(agent).has_mod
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

/// How `idle_target` checks team members on other computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemoteTeamCheck {
    /// Read only the cached fleet listing already held by the worker (no live RPC).
    Cached,
    /// Ask the fleet live once right before closing.
    Live,
    /// Defer the remote check to the closing pass.
    Skip,
}

fn remote_team_working(
    mode: RemoteTeamCheck,
    needed: &std::collections::HashSet<String>,
) -> Option<std::collections::HashSet<String>> {
    match mode {
        RemoteTeamCheck::Skip => Some(std::collections::HashSet::new()),
        RemoteTeamCheck::Cached => crate::worker::fleet::working_elsewhere_cached(needed),
        RemoteTeamCheck::Live => crate::worker::fleet::working_elsewhere(needed),
    }
}

/// Whether a local live team member counts as working for `idle_target`:
/// running, needing approval, asking, or still starting.
fn local_member_working(other: &Agent, start: &str) -> bool {
    let (state, question, _) = idle_state(other, start);
    matches!(state, State::Running | State::Approval)
        || question
        || (state == State::Input && vendetta_protocol::history::asks(question, &other.detail))
        || discovery::starting(other.updated_ms, start)
}

/// Both the `conversation_key` and `process_key` of an active local member, so a
/// member still tracked under `process_key` in `teams.json` after gaining a
/// `session_id` still counts as working.
fn local_working_keys(boot: &str, other: &Agent, start: &str) -> Option<[String; 2]> {
    local_member_working(other, start).then(|| {
        [
            vendetta_protocol::conversation_key(
                boot,
                other.provider.as_str(),
                other.pid,
                start,
                &other.session_id,
            ),
            vendetta_protocol::process_key(boot, other.provider.as_str(), other.pid, start),
        ]
    })
}

#[cfg(test)]
mod unread_tests {
    use super::*;

    /// An idle agent is not stopped while a message is given to it, which may begin a turn; it is
    /// once that is over.
    #[test]
    fn an_idle_agent_is_not_stopped_as_a_message_is_given_to_it() {
        use crate::world::{wait, worker::Worker};
        let worker = Worker::start("idle-stop-given", "");
        worker
            .instance
            .set_var("VENDETTA_TEST_INBOX_GIVES_MS", "300");
        // A program to resume on.
        let command = worker.launcher(false);
        worker
            .configure(&format!("[harnesses.fixture]\ncommand = [{command:?}]\n"))
            .unwrap();
        let agent = worker.start_agent(&worker.dir, "given");
        worker.reply(&agent, "Done");
        worker.status(&agent, json!({"state": "idle", "headless": true}));
        let listed = || {
            let agents = worker.call("list_agents", json!({})).unwrap()["agents"].take();
            let mut found = agents.as_array().unwrap().iter();
            let listed = found.find(|listed| listed["pid"] == agent.pid);
            listed.cloned().unwrap_or_default()
        };
        // It was started without a terminal.
        wait("the agent recorded without a terminal", || {
            let listed = listed();
            let key = listed["conversation_key"].as_str().unwrap_or_default();
            worker.run(|| {
                let mut runs = history::running(key).into_iter();
                let own = vendetta_agents::terminals::headless::server();
                let Some(entry) = runs.find(|entry| entry.server == own) else {
                    return false;
                };
                let to = vendetta_agents::agents::launch::Switch {
                    headless: Some(true),
                    login: None,
                };
                vendetta_agents::agents::launch::switch(&entry, &to).unwrap();
                true
            })
        });
        let mut idle = Value::Null;
        wait("the agent may be stopped", || {
            idle = worker
                .call("idle_agent_status", json!({"id": listed()["id"]}))
                .unwrap();
            idle["eligible"] == true
        });
        let listed = listed();
        let key = listed["conversation_key"].as_str().unwrap();
        let close = || {
            let ask = json!({"id": listed["id"], "activity_key": idle["activity_key"]});
            worker.call("close_idle_agent", ask).unwrap()
        };
        let giving =
            worker.run(|| super::super::conversation::inbox::Claim::of_restart(key).unwrap());
        let closed = close();
        assert_eq!(closed["terminated"], false, "{closed}");
        assert!(!worker.run(|| history::process_exited(agent.pid, &agent.start)));

        worker.run(|| drop(giving));
        let closed = close();
        assert_eq!(closed["terminated"], true, "{closed}");
    }

    #[test]
    fn a_starting_member_counts_as_working_for_idle_target() {
        let _instance = vendetta_instance::Instance::new("starting-member").enter();
        let mut agent: Agent = serde_json::from_value(serde_json::json!({
            "provider": "claude",
            "title": "",
            "pid": std::process::id(),
            "session_id": "",
            "state": "unknown",
            "question_pending": false,
            "detail": "",
            "updated_ms": 0,
            "source": "",
            "cwd": ""
        }))
        .unwrap();
        let start = vendetta_ui_common::process::process_start(std::process::id());
        // A process that just started (age < START_GRACE) counts as working;
        // once updated_ms is non-zero, it is no longer starting.
        assert_eq!(
            local_member_working(&agent, &start),
            discovery::starting(0, &start)
        );
        agent.state = State::Idle;
        agent.updated_ms = 1;
        assert!(!local_member_working(&agent, &start));
        agent.state = State::Running;
        assert!(local_member_working(&agent, &start));
    }

    #[test]
    fn local_working_keys_match_a_member_still_keyed_by_process_key_in_teams() {
        let _instance = vendetta_instance::Instance::new("local-process-key").enter();
        let start = vendetta_ui_common::process::process_start(std::process::id());
        let agent: Agent = serde_json::from_value(serde_json::json!({
            "provider": "claude",
            "title": "",
            "pid": std::process::id(),
            "session_id": "sess-new",
            "state": "running",
            "question_pending": false,
            "detail": "",
            "updated_ms": 1,
            "source": "",
            "cwd": ""
        }))
        .unwrap();
        let keys: std::collections::HashSet<String> = local_working_keys("boot1", &agent, &start)
            .into_iter()
            .flatten()
            .collect();
        let proc_key = vendetta_protocol::process_key("boot1", "claude", agent.pid, &start);
        let conv_key =
            vendetta_protocol::conversation_key("boot1", "claude", agent.pid, &start, "sess-new");
        assert!(keys.contains(&proc_key));
        assert!(keys.contains(&conv_key));

        let mut teams = vendetta_agents::agents::teams::Teams::default();
        teams.assign("mgr", &[proc_key]).unwrap();
        assert!(teams.tree_works("mgr", &keys));
    }

    #[test]
    fn remote_working_fails_safe_when_unlinked() {
        let _instance = vendetta_instance::Instance::new("remote-working-unlinked").enter();
        assert_eq!(
            crate::worker::fleet::working_elsewhere(&std::collections::HashSet::new()),
            Some(std::collections::HashSet::new())
        );
        assert_eq!(
            crate::worker::fleet::working_elsewhere(&std::collections::HashSet::from([
                "w1".to_owned()
            ])),
            None
        );
        // Skip defers without asking; Cached and Live fail safe when no listing is held.
        let needed = std::collections::HashSet::from(["w1".to_owned()]);
        assert_eq!(
            remote_team_working(RemoteTeamCheck::Skip, &needed),
            Some(std::collections::HashSet::new())
        );
        assert_eq!(remote_team_working(RemoteTeamCheck::Cached, &needed), None);
        assert_eq!(remote_team_working(RemoteTeamCheck::Live, &needed), None);
    }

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
