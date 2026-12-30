//! Which agent an input goes to: discovery, the Master and starting it, and the exact live or restored agent a conversation's topic names.

use super::*;
use crate::backend::Whom;
use vendetta_protocol::{ResumedReadiness, resumed_agent_readiness};

/// How often a prompt to a chat history lists as running looks for its
/// agent again, and how long it waits between looks, before refusing.
pub(super) const STARTING: &str = "its agent is starting";
const UNKNOWN_HARNESS: &str =
    "This chat's agent runs, but its computer has not said yet what it can do. Try again shortly";
const UNCHECKED_WORKER: &str =
    "Which worker this chat's agent runs on can't be checked now. Send it again shortly";

impl Router {
    /// Asks which worker this endpoint is in its fleet now, for the links it
    /// writes; a status not read keeps the one known.
    pub(crate) fn learn_fleet(&mut self) {
        if let Ok(status) = self.call("coordinator_status", json!({})) {
            self.fleet_id = status["worker_id"].as_str().map(str::to_owned);
        }
    }

    pub(crate) fn discover(&mut self) -> Result<Vec<Agent>> {
        // Persisted older topics may not have project metadata. Resolve the
        // unique configured master from current discovery, never its topic name.
        self.personal_master = None;
        // Without the worker's harnesses no agent is known: discovery fails,
        // as when the worker does not answer, rather than finding none.
        let harnesses = self.harnesses().clone();
        if harnesses.is_empty() {
            return Err(anyhow::anyhow!("The worker's harnesses are unavailable")
                .context(unlisted::Unlisted));
        }
        // Only a listing that did not come passes by itself: one that can't be read may stay so,
        // and what waited for it would hold up every chat.
        let listed = self.call("list_agents", json!({}));
        let result = listed.map_err(|error| error.context(unlisted::Unlisted))?;
        self.partial_listing = result["partial"] == true;
        // Asked only where a key of another place (a worker, a sandbox, a person)
        // is in play, listed or held.
        let wrapped = |key: &str| {
            vendetta_protocol::worker_identity(key).is_some()
                || vendetta_protocol::sandbox_identity(key).is_some()
                || vendetta_protocol::peer_identity(key).is_some()
        };
        let fleet = || {
            result["agents"].as_array().is_some_and(|agents| {
                agents
                    .iter()
                    .any(|agent| agent["conversation_key"].as_str().is_some_and(wrapped))
            }) || self
                .state
                .topics
                .iter()
                .any(|topic| wrapped(&topic.conversation_key))
        };
        if !self.transport.capabilities().away_from_worker && fleet() {
            self.learn_fleet();
        }
        let values = result["agents"]
            .as_array()
            .context("Invalid agent discovery response")?;
        let mut agents = Vec::new();
        self.unknown_harness.clear();
        for value in values {
            // Agents of harnesses not listed cannot affect routing, even if
            // their schema differs, but their chats have not ended.
            if !value["provider"]
                .as_str()
                .is_some_and(|provider| harnesses.get(provider).is_some())
            {
                let key = value["conversation_key"].as_str();
                self.unknown_harness.extend(key.map(str::to_owned));
                continue;
            }
            if let Some(agent) = listed_agent(value)? {
                agents.push(agent);
            }
        }
        self.drop_replaced(&mut agents);
        self.personal_master = self
            .master(&agents)
            .map(|master| (master.conversation_key.clone(), master.process_key.clone()));
        self.observe_agents(&agents);
        Ok(agents)
    }

    /// Drops from a listing a process that has exited while another runs its conversation: right
    /// after it was replaced, both are listed.
    fn drop_replaced(&self, agents: &mut Vec<Agent>) {
        let shared = |agent: &Agent| {
            let mut others = agents.iter();
            others.any(|other| {
                other.conversation_key == agent.conversation_key
                    && other.process_key != agent.process_key
            })
        };
        let gone: Vec<String> = agents
            .iter()
            .filter(|agent| shared(agent) && self.control.process_gone(&agent.process_key).gone)
            .map(|agent| agent.process_key.clone())
            .collect();
        agents.retain(|agent| !gone.contains(&agent.process_key));
    }

    /// Whether the worker marks `agent` the Master, while the owner has one.
    /// Every other agent in Chats is a chat, routed as any agent is.
    pub(super) fn is_master(&self, agent: &Agent) -> bool {
        self.has_master && agent.master
    }

    pub(super) fn master<'a>(&self, agents: &'a [Agent]) -> Option<&'a Agent> {
        let mut matches = agents.iter().filter(|agent| self.is_master(agent));
        let first = matches.next()?;
        (matches.next().is_none() && unique(agents, first)).then_some(first)
    }

    /// Whether what is written in `chat` goes to the agent of `topic`: its own
    /// chat, or the main one for the Master.
    pub(super) fn chat_of(&self, topic: &Topic, chat: &Destination) -> bool {
        topic.destination.as_ref() == Some(chat)
            || (chat.thread.is_none()
                && self.has_master
                && self.last_master.as_ref() == Some(&topic.conversation_key))
    }

    /// The Master that ran last, where another one starts.
    pub(super) fn last_master_ran(&self) -> Option<Whom> {
        let topic = self.state.topics.iter().find(|topic| {
            !topic.deleted && self.last_master.as_ref() == Some(&topic.conversation_key)
        })?;
        let keys = (topic.conversation_key.as_str(), topic.process_key.as_str());
        Some(Whom::from(keys))
    }

    /// Called only for a freshly claimed, validated root prompt. The update claim
    /// is already durable; neither the prompt nor startup is replayed on restart.
    pub(super) fn start_root_master(&mut self) -> Result<Agent> {
        ensure!(self.starts_master(), "Master startup is not configured");
        // The worker launches what its own `[master.start]` says.
        let last = self.last_master_ran();
        let receipt = self.asked("start_master", |router| router.control.start_master(last))?;
        let field = |name: &str| -> Result<String> {
            receipt[name]
                .as_str()
                .filter(|value| bounded(value, 512))
                .map(str::to_owned)
                .context("Invalid Master launch identity")
        };
        let session = field("tmux_session_id")?;
        let window = field("window")?;
        let pane = field("pane")?;
        let server = receipt["server_key"]
            .as_str()
            .filter(|value| bounded(value, 4096))
            .context("Missing Master physical server identity")?;
        ensure!(
            receipt["project"] == vendetta_protocol::CHATS
                && receipt["target"] == format!("{session}:{window}.{pane}")
                && receipt["created"].is_boolean(),
            "Invalid Master launch receipt"
        );
        let deadline = Instant::now() + self.master_start_timeout.min(Duration::from_secs(30));
        let mut identity: Option<(String, String, String)> = None;
        loop {
            self.active()?;
            let agents = self.discover()?;
            if agents.iter().any(|agent| self.is_master(agent)) {
                let agent = self
                    .master(&agents)
                    .context("Master startup identity is ambiguous")?;
                ensure!(
                    agent.tmux_session_id == session
                        && agent.window == window
                        && agent.pane == pane
                        && agent.server_key.as_deref() == Some(server),
                    "Master appeared on a different pane; nothing was submitted"
                );
                ensure!(
                    !agent.question_pending && agent.state != AgentState::Approval,
                    "Master needs local approval or a question answer; this prompt will not be replayed"
                );
                // A process-only identity may settle to a conversation once, but
                // a known conversation or process must never change under this prompt.
                if let Some((process, conversation, id)) = &identity {
                    ensure!(
                        agent.process_key == *process
                            && (conversation.is_empty()
                                || (agent.conversation_key == *conversation && agent.id == *id)),
                        "Master identity changed during startup"
                    );
                }
                identity = Some((
                    agent.process_key.clone(),
                    if agent.session_id.is_empty() {
                        String::new()
                    } else {
                        agent.conversation_key.clone()
                    },
                    agent.id.clone(),
                ));
                // A starting wrapper can still exec the provider, which renews its
                // handle under the same process key. This check only reads.
                let checked = match self.call(
                    "read_agent",
                    json!({"id":agent.id,"lines":1,"check_input":true}),
                ) {
                    Ok(checked) => checked,
                    Err(_) if Instant::now() < deadline => {
                        std::thread::sleep(
                            Duration::from_millis(200)
                                .min(deadline.saturating_duration_since(Instant::now())),
                        );
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                ensure!(
                    checked["id"] == agent.id && checked["untrusted"] == true,
                    "Invalid Master readiness inspection"
                );
                ensure!(
                    !matches!(
                        checked["input_blocked_reason"].as_str(),
                        Some("approval" | "question_pending")
                    ),
                    "Master needs local intervention; this prompt will not be replayed"
                );
                if (!self.has(agent.provider.as_str(), Capability::Transcripts)
                    || !agent.session_id.is_empty())
                    && matches!(
                        agent.state,
                        AgentState::Idle | AgentState::Input | AgentState::Running
                    )
                    && checked["input_ready"] == true
                    && checked["input_blocked_reason"].is_null()
                {
                    let fresh = self.discover()?;
                    let fresh = self
                        .master(&fresh)
                        .context("Master changed during readiness inspection")?;
                    ensure!(
                        fresh.id == agent.id
                            && fresh.process_key == agent.process_key
                            && fresh.conversation_key == agent.conversation_key
                            && fresh.tmux_session_id == session
                            && fresh.window == window
                            && fresh.pane == pane
                            && fresh.server_key.as_deref() == Some(server)
                            && !fresh.question_pending
                            && matches!(
                                fresh.state,
                                AgentState::Idle | AgentState::Input | AgentState::Running
                            ),
                        "Master changed during readiness inspection"
                    );
                    let fresh = fresh.clone();
                    self.confirm_root_master(&fresh)?;
                    self.adopt(&fresh, true)?;
                    return Ok(fresh);
                }
            } else {
                ensure!(identity.is_none(), "Master disappeared during startup");
            }
            ensure!(
                Instant::now() < deadline,
                "Master readiness deadline expired; this prompt will not be replayed. Send a new prompt once ready"
            );
            std::thread::sleep(
                Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    pub(super) fn confirm_root_master(&mut self, agent: &Agent) -> Result<()> {
        let target = format!("{}:{}.{}", agent.tmux_session_id, agent.window, agent.pane);
        let server = agent
            .server_key
            .as_deref()
            .context("Missing Master physical server identity")?;
        let receipt = self.call(
            "confirm_master_start",
            json!({
                "project": vendetta_protocol::CHATS, "target": target, "server_key": server, "id": agent.id,
            }),
        )?;
        ensure!(
            receipt["confirmed"] == true,
            "Master startup confirmation was not acknowledged"
        );
        Ok(())
    }

    pub(crate) fn target(&mut self, key: &str, root: bool) -> Result<Agent> {
        let agents = self.discover()?;
        self.target_in(&agents, key, root)
    }

    /// [`Self::target`] in a listing already read.
    pub(super) fn target_in(&mut self, agents: &[Agent], key: &str, root: bool) -> Result<Agent> {
        let Some(agent) = agents.iter().find(|agent| agent.conversation_key == key) else {
            // Out of reach is not gone.
            if self.partial_listing {
                return Err(anyhow::anyhow!("The worker just started").context(unlisted::Unlisted));
            }
            if self.unknown_harness.contains(key) {
                return Err(sandboxes::SandboxRefused::new(UNKNOWN_HARNESS).into());
            }
            if let Some((why, once)) = self.worker_away(key) {
                let sentence = format!("{why}. Try again once {once}");
                return Err(sandboxes::SandboxRefused::new(&sentence).into());
            }
            let chat = self
                .state
                .topics
                .iter()
                .position(|topic| topic.conversation_key == key && !topic.deleted);
            if chat.is_some_and(|index| self.unnamed(index)) && self.ended_already(key).is_none() {
                return Err(sandboxes::SandboxRefused::new(&self.unnamed_sentence()).into());
            }
            anyhow::bail!("Selected agent is no longer live");
        };
        ensure!(
            unique(agents, agent),
            "Selected agent identity is ambiguous; nothing was sent"
        );
        ensure!(
            self.state
                .topics
                .iter()
                .find(|topic| topic.conversation_key == key)
                .is_some_and(|topic| topic.provider == agent.provider),
            "Conversation provider changed; nothing was sent"
        );
        if root {
            ensure!(
                self.master(agents)
                    .is_some_and(|master| master.id == agent.id),
                "Master is absent or ambiguous; nothing was sent"
            );
        }
        self.handles.insert(key.into(), agent.clone());
        Ok(agent.clone())
    }

    /// Why the agent of conversation `key` can't be reached now, and once what
    /// it can be, when another worker runs it that this side can't see; none
    /// when that is not why.
    pub(super) fn worker_away(&self, key: &str) -> Option<(String, &'static str)> {
        use crate::backend::Reach;
        let (worker, _) = vendetta_protocol::worker_identity(key)?;
        if self.transport.capabilities().own_alone {
            return Some((
                "This chat's agent runs on another worker".into(),
                "the app is connected to the coordinator",
            ));
        }
        let (why, once) = match self.control.reach(worker) {
            Reach::Linked => return None,
            Reach::Down(name) => (
                format!("worker {name}, which can't be reached now"),
                "it is back",
            ),
            Reach::CoordinatorDown => (
                "another worker, and this one has no link to the coordinator now".to_owned(),
                "it is linked",
            ),
            Reach::Unknown => (
                "another worker, which doesn't list this conversation now: it may be down"
                    .to_owned(),
                "it is back",
            ),
        };
        Some((format!("This chat's agent runs on {why}"), once))
    }

    /// What a chat needs whose computer is not known ([`Self::unnamed`]).
    pub(super) fn unnamed_sentence(&self) -> String {
        let Ok(listed) = self.control.call("list_workers", json!({})) else {
            return UNCHECKED_WORKER.into();
        };
        let away: Vec<&str> = listed["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|worker| worker["state"] != "linked")
            .filter_map(|worker| worker["name"].as_str())
            .collect();
        names::unnamed_sentence(&away)
    }

    /// Why the call `name` can't go: it acts on a conversation of `args` whose
    /// computer is not known, and the worker it reaches would take that for its
    /// own copy. A listing only looks for it.
    pub(super) fn unnamed_target(&self, name: &str, args: &Value) -> Option<anyhow::Error> {
        if name.starts_with("list_") || !self.transport.capabilities().away_from_worker {
            return None;
        }
        let several = args["agents"].as_array().into_iter().flatten();
        let mut keys = several
            .chain([&args["agent"], &args["conversation_key"]])
            .filter_map(Value::as_str);
        keys.any(|key| vendetta_protocol::worker_identity(key).is_none())
            .then(|| sandboxes::SandboxRefused::new(&self.unnamed_sentence()).into())
    }

    pub(super) fn bind_process(&mut self, index: usize, agent: &Agent) {
        // What the process before asked, another process cannot answer.
        let topic = &self.state.topics[index];
        if !topic.process_key.is_empty() && topic.process_key != agent.process_key {
            let _ = self.retire_asks(
                index,
                crate::app_wire::Answerable::no_longer(
                    crate::app_wire::UnanswerableReason::Restarted,
                ),
            );
        }
        let transcripts = self.has(agent.provider.as_str(), Capability::Transcripts);
        let topic = &mut self.state.topics[index];
        topic.process_key.clone_from(&agent.process_key);
        topic.question_id = None;
        topic.question_pending = false;
        if !transcripts {
            topic.state = None;
            topic.observed_ms = None;
        }
        self.questions.remove(&agent.conversation_key);
        self.live_text.remove(&agent.conversation_key);
    }

    /// Binds the topic to `agent`, which runs its conversation now. A racing
    /// discovery must not checkpoint new input against the dead process and
    /// later retire it as though that input had exited.
    pub(super) fn follow(&mut self, index: usize, agent: &Agent) -> Result<()> {
        if self.state.topics[index].process_key == agent.process_key {
            return Ok(());
        }
        self.bind_process(index, agent);
        self.state.topics[index].closed = false;
        self.state.topics[index].closing = false;
        self.save()
    }

    /// Whether history lists the conversation as running.
    pub(super) fn history_running(&mut self, key: &str) -> Result<bool> {
        let history = self.call("list_history", json!({"conversation_key": key}))?;
        Ok(history["entries"].as_array().is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| entry["conversation_key"] == key && entry["exited"] == false)
        }))
    }

    /// The agent of topic `index` where it ended, or is being stopped, and its worker saves
    /// `update` and starts it again for that.
    pub(super) fn ended_target(
        &mut self,
        index: usize,
        update: &Incoming,
    ) -> Result<Option<Agent>> {
        let text = update.text.as_deref().unwrap_or_default();
        let topic = &self.state.topics[index];
        let key = topic.conversation_key.clone();
        if !topic.session_known || commands::new_command(text) || !self.savable(update, &key) {
            return Ok(None);
        }
        let agents = self.discover()?;
        let topic = &self.state.topics[index];
        let exiting = matches!(topic.pending, Some(Pending::Terminate { .. }));
        let ended = match agents.iter().find(|agent| agent.conversation_key == key) {
            Some(agent) => (unique(&agents, agent) && (exiting || waiting::stopping(agent)))
                .then(|| agent.clone()),
            None if self.partial_listing
                || self.unnamed(index)
                || self.unknown_harness.contains(&key) =>
            {
                None
            }
            // Also where it is not known to have ended: its worker finds out.
            None => match self.history_entry(&key, |entry| entry["saves_messages"] == true)? {
                Some(entry) => listed_agent(&entry)?,
                None => None,
            },
        };
        let Some(mut agent) = ended else {
            return Ok(None);
        };
        let saves = agent.shared.is_none()
            && agent.provider == self.state.topics[index].provider
            && self.goes_saved(update, &agent);
        agent.stopping_ms = Some(vendetta_protocol::now_ms_i64());
        Ok(saves.then_some(agent))
    }

    /// Only a newly claimed owner prompt may call this; polling never launches.
    pub(super) fn prompt_target(
        &mut self,
        index: usize,
        sequence: i64,
        timeout: Duration,
        bound_process: Option<&str>,
    ) -> Result<Agent> {
        self.release_earlier_input(index, sequence)?;
        let topic = &self.state.topics[index];
        ensure!(
            topic.session_known
                && !topic.deleted
                && !topic.superseded
                && (!topic.closing || topic.closed),
            "This topic cannot be resumed; inspect its saved conversation locally"
        );
        ensure!(
            bound_process.is_none_or(|process| process == topic.process_key),
            "The captured input binding changed before restoration"
        );
        let key = topic.conversation_key.clone();
        let provider = topic.provider.clone();
        let live = self
            .discover()?
            .iter()
            .any(|agent| agent.conversation_key == key);
        if !live && self.unnamed(index) {
            if let Some(sentence) = self.ended_already(&key) {
                return Err(sandboxes::SandboxRefused::gone(sentence).into());
            }
            return Err(sandboxes::SandboxRefused::new(&self.unnamed_sentence()).into());
        }
        if !live && self.partial_listing {
            return Err(anyhow::anyhow!("The worker just started").context(unlisted::Unlisted));
        }
        if !live && self.unknown_harness.contains(&key) {
            return Err(waiting::NotYet::because(UNKNOWN_HARNESS));
        }
        // History has it running, but this discovery did not name it: a scan
        // that briefly lost the agent's session. The running agent gets the
        // message; it is never resumed, nor the message refused.
        if !live && self.history_running(&key)? {
            return Err(waiting::NotYet::because(
                "its agent runs, and Vendetta can't reach it this moment",
            ));
        }
        if live {
            let agent = self.target(&key, false)?;
            ensure!(
                bound_process.is_none_or(|process| process == agent.process_key),
                "The captured input process was replaced outside this restoration"
            );
            ensure!(
                !self.idle_stop_requested(&key, &agent.process_key),
                "An inactivity stop was already requested for this exact process. Send it again once the agent has ended"
            );
            self.adopt(&agent, false)?;
            if let Some(Pending::Resume {
                sequence: previous,
                previous_process,
            }) = &self.state.topics[index].pending
            {
                if sequence < *previous || agent.process_key == *previous_process {
                    return Err(waiting::NotYet::because(STARTING));
                }
                self.state.topics[index].pending = None;
                self.save()?;
            }
            ensure!(
                self.state.topics[index].pending.is_none(),
                "An earlier operation is unresolved"
            );
            self.follow(index, &agent)?;
            return Ok(agent);
        }
        match self.state.topics[index].pending {
            None | Some(Pending::Input { .. }) => {}
            // Whether that launch came is not known: never another beside it.
            Some(Pending::Resume { .. }) => return Err(waiting::NotYet::because(STARTING)),
            _ => anyhow::bail!("An earlier operation is unresolved"),
        }
        let history = self.call("list_history", json!({"conversation_key": key}))?;
        let entries = history["entries"]
            .as_array()
            .context("History is unavailable")?;
        let mut matching = entries
            .iter()
            .filter(|entry| entry["conversation_key"] == key);
        let Some(entry) = matching.next() else {
            // Another worker's, while this one can't see that worker: not gone,
            // only out of reach, so never the advice to delete it.
            if let Some((why, _)) = self.worker_away(&key) {
                return Err(waiting::NotYet::because(&why));
            }
            if history["incomplete"] == true {
                return Err(waiting::NotYet::because(
                    "what its agent runs on can't be reached this moment",
                ));
            }
            let process_key = self.state.topics[index].process_key.clone();
            let sentence = self.ended_sentence(&process_key);
            return Err(sandboxes::SandboxRefused::gone(sentence).into());
        };
        ensure!(
            matching.next().is_none(),
            "Saved conversation is ambiguous; select its exact transcript locally"
        );
        // Someone else restores it. A start that never comes is not waited for.
        if entry["resumed"] == true && !self.waited_long(&key) {
            return Err(waiting::NotYet::because(STARTING));
        }
        ensure!(
            entry["provider"] == provider
                && entry["exited"] == true
                && entry["resumed"] == false
                && entry["session_id"]
                    .as_str()
                    .is_some_and(|id| bounded(id, 8192))
                // A sandbox's entry names no folder here; its sandbox resumes it.
                && (vendetta_protocol::sandbox_identity(vendetta_protocol::on_its_worker(&key)).is_some()
                    || entry["cwd"]
                        .as_str()
                        .is_some_and(|cwd| Path::new(cwd).is_absolute()))
                && entry["process_key"]
                    .as_str()
                    .is_some_and(|key| bounded(key, 8192)),
            "Saved conversation metadata is incomplete or already running; inspect it locally"
        );
        ensure!(
            bound_process.is_none_or(|process| entry["process_key"] == process),
            "The saved process differs from the captured input binding"
        );
        let id = entry["id"]
            .as_str()
            .filter(|id| bounded(id, 512))
            .context("Invalid history handle")?;
        let before = (
            self.state.topics[index].pending.clone(),
            self.state.topics[index].retired_input.clone(),
        );
        self.state.topics[index].pending = Some(Pending::Resume {
            sequence,
            previous_process: self.state.topics[index].process_key.clone(),
        });
        self.save()?;
        // Control repeats history/liveness checks immediately before Tmux::restore.
        // Even an error leaves the claim durable; never retry an uncertain launch.
        // A sandbox refusal reached nothing, so the topic is as it was.
        let receipt = match self.call("resume_agent", json!({"id":id})) {
            Err(error) if sandboxes::refused(&error).is_some() => {
                (
                    self.state.topics[index].pending,
                    self.state.topics[index].retired_input,
                ) = before;
                self.save()?;
                return Err(error);
            }
            receipt => receipt?,
        };
        // A sandbox's terminal is its own: its agent is known by its sandbox
        // and the process the receipt names, never by a host pane.
        let sandbox = vendetta_protocol::sandbox_identity(vendetta_protocol::on_its_worker(&key))
            .map(|(name, _)| name.to_owned());
        let resumed = match &sandbox {
            Some(name) => {
                ensure!(
                    receipt["sandbox"]["name"] == name.as_str(),
                    "Resumed sandbox differs from the conversation's"
                );
                Resumed::Sandbox {
                    name: name.clone(),
                    process: receipt["process_key"]
                        .as_str()
                        .filter(|value| bounded(value, 8192))
                        .map(str::to_owned),
                }
            }
            None => Resumed::Host {
                target: receipt["target"]
                    .as_str()
                    .filter(|value| bounded(value, 512))
                    .context("Missing resumed terminal target")?
                    .to_owned(),
                server: receipt["server_key"]
                    .as_str()
                    .filter(|value| bounded(value, 4096))
                    .context("Missing resumed physical server identity")?
                    .to_owned(),
            },
        };
        let deadline = Instant::now() + timeout;
        loop {
            self.active()?;
            let agents = match self.discover() {
                // The agent starts meanwhile.
                Err(_) if Instant::now() < deadline && !self.control.closed() => {
                    self.active()?;
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                listed => listed?,
            };
            // A sandbox's listing can lag its receipt: wait for the very
            // process it names.
            if let Some(agent) = agents.iter().find(|agent| {
                agent.conversation_key == key
                    && (matches!(resumed, Resumed::Host { .. }) || resumed.matches(agent))
            }) {
                ensure!(
                    unique(&agents, agent) && agent.provider == provider,
                    "More than one agent runs this conversation"
                );
                ensure!(
                    resumed.matches(agent),
                    "Resumed terminal differs from its exact launch receipt"
                );
                ensure!(
                    agent.process_key != self.state.topics[index].process_key,
                    "Resume has not produced a new exact process"
                );
                if agent.question_pending || agent.state == AgentState::Approval {
                    return Err(idle_timeout::ResumeNotReady(agent.process_key.clone()).into());
                }
                let checked = self.call(
                    "read_agent",
                    json!({"id":agent.id,"lines":1,"check_input":true}),
                )?;
                match resumed_agent_readiness(
                    agent.state,
                    agent.question_pending,
                    true,
                    &checked,
                    &agent.id,
                )? {
                    ResumedReadiness::Ready => {
                        let fresh = self.target(&key, false)?;
                        ensure!(
                            fresh.id == agent.id
                                && fresh.process_key == agent.process_key
                                && resumed.matches(&fresh)
                                && !fresh.question_pending
                                && matches!(
                                    fresh.state,
                                    AgentState::Idle | AgentState::Input | AgentState::Running
                                ),
                            "Resumed process changed during readiness inspection"
                        );
                        self.bind_process(index, &fresh);
                        self.state.topics[index].closing = false;
                        self.state.topics[index].pending = None;
                        self.state.topics[index].closed = false;
                        self.save()?;
                        return Ok(fresh);
                    }
                    ResumedReadiness::Blocked(_) => {
                        return Err(idle_timeout::ResumeNotReady(agent.process_key.clone()).into());
                    }
                    ResumedReadiness::Pending => {
                        if Instant::now() >= deadline {
                            return Err(
                                idle_timeout::ResumeNotReady(agent.process_key.clone()).into()
                            );
                        }
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(waiting::NotYet::because(STARTING));
            }
            std::thread::sleep(
                Duration::from_millis(200).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }

    pub(super) fn read_snapshot(&mut self, agent: &Agent) -> Result<String> {
        let result = self.call("read_agent", json!({"id": agent.id}))?;
        ensure!(
            result["id"] == agent.id && result["untrusted"] == true,
            "Stale agent snapshot"
        );
        Ok(result["text"]
            .as_str()
            .context("Invalid agent snapshot")?
            .into())
    }
}

/// An entry of `list_agents` or `list_history`, read; none for one to leave out.
pub(super) fn listed_agent(value: &Value) -> Result<Option<Agent>> {
    // Another worker writes its entries as it likes: one that cannot be
    // read is left out, and holds up no other chat.
    let elsewhere = value["process_key"]
        .as_str()
        .is_none_or(|key| vendetta_protocol::worker_identity(key).is_some());
    let read = serde_json::from_value(value.clone())
        .ok()
        // A sandbox it names must be one this plugin can read: it is
        // never matched by pane or process, as a host agent would be.
        .filter(|agent: &Agent| {
            agent
                .sandbox
                .as_ref()
                .is_none_or(|sandbox| vendetta_protocol::valid_sandbox_name(&sandbox.name))
        })
        .context("Invalid agent discovery metadata");
    let mut agent = match read {
        Err(_) if elsewhere => return Ok(None),
        read => read?,
    };
    // Another person's agent: listed only with its sharer, in a
    // group of their own; one that names no valid person is skipped.
    if let Some(shared) = &agent.shared {
        if !vendetta_protocol::valid_person_name(&shared.person)
            || vendetta_protocol::peer_identity(vendetta_protocol::on_its_worker(
                &agent.process_key,
            ))
            .is_none_or(|(person, _)| person != shared.person)
        {
            return Ok(None);
        }
        agent.project = crate::shared_project(&shared.person, &agent.project);
    }
    // A provider that titles a shared conversation by its first prompt
    // names it by the worker's sender line: no title at all.
    if vendetta_protocol::sharing::Sender::parse(agent.title.trim()).is_some() {
        agent.title.clear();
    }
    let known = bounded(&agent.id, 512)
        && bounded(&agent.conversation_key, 8192)
        && bounded(&agent.process_key, 8192)
        && (agent.session_id.is_empty() == (agent.conversation_key == agent.process_key));
    let placed =
        bounded(crate::project_key(&agent), 8192) && crate::project_title(&agent).len() <= 8192;
    if elsewhere && !(known && placed) {
        return Ok(None);
    }
    ensure!(known, "Invalid agent identity");
    Ok(Some(agent))
}
