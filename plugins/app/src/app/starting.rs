//! New agents' chats, opened on Create before the agent starts: each start's
//! phase as the chat shows it (`wire::Start`), the launch the router binds
//! the agent by, and the first message shown at once.
use super::*;

/// Starts at once; Create is refused beyond this.
pub(crate) const MAX_STARTS: usize = 8;

/// A start as saved with its chat: its phase and the owner's choices,
/// never the first message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartRecord {
    pub phase: wire::StartPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub since_ms: i64,
    #[serde(default)]
    pub retry: bool,
    #[serde(default)]
    pub manager: bool,
    /// The worker's `create_agent` arguments without the first message.
    pub choices: Value,
}

/// The launch the router binds a new agent by, kept until it is bound.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LaunchRecord {
    pub provider: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// The worker's launch call has no receipt yet: the router holds new
    /// agents of this provider in this project.
    #[serde(default)]
    pub in_flight: bool,
    /// Its agent exited before the router bound it: the chat reads exited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exited: bool,
    /// The conversation of the manager whose team it joins: the chat shows
    /// under that manager's, muted, until bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
}

/// A start's first message as the worker takes it, kept in memory only.
#[derive(Clone, Debug, Default)]
pub(crate) struct Prepared {
    pub prompt: Option<String>,
    pub images: Vec<Value>,
    pub files: bool,
    /// Files saved for it, removed when nothing will read them.
    pub written: Vec<PathBuf>,
}

/// What only this process knows of a start.
#[derive(Default)]
pub(crate) struct Run {
    /// The first message's ID in the chat.
    pub message: Option<String>,
    pub first: Option<Prepared>,
    /// A voice note still to transcribe, before the first message goes.
    pub voice: Option<Vec<u8>>,
    /// The start's thread is running.
    pub running: bool,
    /// The chat was deleted: the thread stops and deletes what it started.
    pub cancelled: bool,
}

impl StartRecord {
    pub(crate) fn wire(&self) -> wire::Start {
        wire::Start {
            phase: self.phase,
            reason: self.reason.clone(),
            since_ms: self.since_ms,
            retry: self.retry,
            manager: self.manager,
        }
    }
}

impl State {
    pub(crate) fn start_of(&self, topic: &str) -> Option<&StartRecord> {
        self.persisted.topics.get(topic)?.start.as_ref()
    }

    /// A ready chat's agent exited before the router bound it; a `topic` event follows.
    pub(crate) fn launch_exited(&mut self, topic: &str) -> Result<()> {
        self.update_topic(topic, |meta| {
            if let Some(launch) = meta.launch.as_mut() {
                launch.exited = true;
            }
        })
    }

    pub(crate) fn launch_of(&self, topic: &str) -> Option<&LaunchRecord> {
        self.persisted.topics.get(topic)?.launch.as_ref()
    }

    pub(crate) fn run_mut(&mut self, topic: &str) -> &mut Run {
        self.starts.entry(topic.to_owned()).or_default()
    }

    pub(crate) fn run(&self, topic: &str) -> Option<&Run> {
        self.starts.get(topic)
    }

    pub(crate) fn forget_run(&mut self, topic: &str) -> Option<Run> {
        self.starts.remove(topic)
    }

    fn update_topic(&mut self, topic: &str, change: impl FnOnce(&mut TopicMeta)) -> Result<()> {
        let meta = self
            .persisted
            .topics
            .get_mut(topic)
            .filter(|meta| !meta.deleted)
            .context("That chat is gone")?;
        change(meta);
        let meta = meta.clone();
        self.save()?;
        self.emit_topic(&meta);
        Ok(())
    }

    /// A start's next phase; a `topic` event follows.
    pub(crate) fn set_phase(
        &mut self,
        topic: &str,
        phase: wire::StartPhase,
        reason: Option<String>,
        retry: bool,
    ) -> Result<()> {
        let now = crate::app_devices::now_ms();
        self.update_topic(topic, |meta| {
            if let Some(start) = meta.start.as_mut() {
                if start.phase != phase {
                    start.since_ms = now;
                }
                start.phase = phase;
                start.reason = reason;
                start.retry = retry && phase == wire::StartPhase::Failed;
            }
        })
    }

    /// The agent is ready: the chat shows its own state from now on.
    pub(crate) fn end_start(&mut self, topic: &str) -> Result<()> {
        self.update_topic(topic, |meta| meta.start = None)
    }

    pub(crate) fn set_launch(&mut self, topic: &str, launch: Option<LaunchRecord>) -> Result<()> {
        self.update_topic(topic, |meta| meta.launch = launch)
    }

    /// Opens a new agent's chat in its project's group, starting.
    pub(crate) fn open_chat(
        &mut self,
        project: &str,
        name: Option<&str>,
        title: &str,
        record: StartRecord,
        launch: LaunchRecord,
    ) -> Result<String> {
        ensure!(
            self.starts.values().filter(|run| run.running).count() < MAX_STARTS,
            "{MAX_STARTS} agents are starting already; try again once one is up"
        );
        ensure!(
            self.persisted.topics.len() < MAX_TOPICS,
            "App topic limit reached"
        );
        let name = name
            .map(str::to_owned)
            .or_else(|| self.project_names.get(project).cloned());
        let group = match self.group_of(project) {
            Some(group) => group,
            None => {
                let id = format!("g{}", self.next_id());
                self.persisted.groups.insert(id.clone(), project.into());
                if let Some(name) = &name {
                    self.set_group_name(&id, project, name);
                }
                let group = self.wire_group(&id, project);
                self.emit(json!({"type": "group", "group": group}));
                id
            }
        };
        let id = format!("t{}", self.next_id());
        let topic = TopicMeta {
            id: id.clone(),
            name: title.into(),
            group: Some(group),
            created_ms: crate::app_devices::now_ms(),
            deleted: false,
            read: 0,
            avatar: None,
            pins: Vec::new(),
            start: Some(record),
            launch: Some(launch),
            fleet_key: None,
            worker: None,
            unread: Vec::new(),
        };
        self.persisted.topics.insert(id.clone(), topic.clone());
        self.save()?;
        self.emit_topic(&topic);
        Ok(id)
    }

    /// The chat opened for an agent the router would give one: matched by
    /// its launch's process or conversation key, or server and pane, and
    /// provider; held while a launch of its provider has no receipt, if
    /// Vendetta launched it or it is in that launch's project.
    pub(crate) fn opened_for(&self, agent: &crate::router::Agent) -> crate::Opened {
        let mut hold = false;
        for meta in self.persisted.topics.values().filter(|meta| !meta.deleted) {
            let Some(launch) = &meta.launch else {
                continue;
            };
            // A launch whose provider is not known yet is the worker default's: any.
            if !launch.provider.is_empty() && launch.provider != agent.provider.as_str() {
                continue;
            }
            if launch.in_flight {
                // Its keys come with the worker's reply, which under load can
                // come after the agent is listed, and the worker may list it
                // in another project than the one asked for (Chats): any agent
                // Vendetta launched waits for that reply too.
                hold |= agent.managed || launch.project == crate::project_key(agent);
                continue;
            }
            let by_key = launch.process_key.as_deref() == Some(agent.process_key.as_str())
                || launch
                    .conversation_key
                    .as_deref()
                    .is_some_and(|key| key == agent.conversation_key);
            let by_pane = match (&launch.server_key, &launch.pane) {
                (Some(server), Some(pane)) => {
                    agent.server_key.as_deref() == Some(server.as_str()) && agent.pane == *pane
                }
                _ => false,
            };
            if by_key || by_pane {
                return crate::Opened::Bind(Destination {
                    channel: CHANNEL.into(),
                    thread: Some(meta.id.clone()),
                    group: meta.group.clone(),
                });
            }
        }
        if hold {
            crate::Opened::Hold
        } else if let Some(meta) = self.held_for(agent) {
            crate::Opened::Adopt(Destination {
                channel: CHANNEL.into(),
                thread: Some(meta.id.clone()),
                group: meta.group.clone(),
            })
        } else {
            crate::Opened::None
        }
    }

    /// Chats the router bound: their launch has done its work.
    pub(crate) fn launches_bound(&mut self, topics: &[String]) {
        let mut changed = false;
        for topic in topics {
            if let Some(meta) = self.persisted.topics.get_mut(topic)
                && meta.launch.take().is_some()
            {
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a bound chat's launch was not saved: {error:#}");
        }
    }

    /// The first message's delivery, on its message: `accepted` and read
    /// once the agent took it; `dropped` when it never will.
    pub(crate) fn first_outcome(&mut self, topic: &str, taken: bool, reason: Option<String>) {
        let Some(id) = self.run(topic).and_then(|run| run.message.clone()) else {
            return;
        };
        let key = Some(topic.to_owned());
        let Some(message) = self.message_mut(&key, &id) else {
            return;
        };
        if taken {
            message.outcome = Some(wire::Outcome::Accepted);
            message.receipt = Some(wire::Receipt::Read);
        } else {
            message.receipt = Some(wire::Receipt::Dropped);
            message.reason = reason;
        }
        self.emit_edit(&key, &id);
    }

    /// The server's own line in a chat, as an agent message.
    pub(crate) fn notice(&mut self, topic: &str, text: &str) {
        let id = self.next_id();
        let message = wire::Message::new(
            id.to_string(),
            Some(topic.to_owned()),
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        self.push_message(message);
    }

    /// A read-only command the owner sent a starting chat, shown as theirs
    /// and taken; its ID.
    pub(crate) fn owner_command(&mut self, topic: &str, client_id: &str, text: &str) -> String {
        let id = self.next_id().to_string();
        let mut message = wire::Message::new(
            id.clone(),
            Some(topic.to_owned()),
            Sender::Owner,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.client_id = Some(client_id.to_owned());
        message.outcome = Some(wire::Outcome::Accepted);
        self.push_message(message);
        id
    }

    /// Deletes a starting chat at once, as a deleted topic goes.
    pub(crate) fn delete_starting(&mut self, topic: &str) -> Result<()> {
        let meta = self
            .persisted
            .topics
            .get_mut(topic)
            .filter(|meta| !meta.deleted)
            .context("That chat is gone")?;
        ensure!(
            meta.start.is_some() || meta.launch.is_some(),
            "That chat is not starting"
        );
        meta.deleted = true;
        meta.start = None;
        let avatar = meta.avatar.take();
        meta.pins.clear();
        self.save()?;
        self.forget_avatar(avatar.as_ref());
        self.messages.remove(&Some(topic.to_owned()));
        self.queues.remove(topic);
        self.emit(json!({"type": "topic_deleted", "topic": topic}));
        Ok(())
    }

    /// A deleted chat's launch, taken once its start stopped.
    pub(crate) fn take_launch(&mut self, topic: &str) -> Option<LaunchRecord> {
        let launch = self.persisted.topics.get_mut(topic)?.launch.take();
        if launch.is_some()
            && let Err(error) = self.save()
        {
            eprintln!("app: a deleted chat's launch was not saved: {error:#}");
        }
        launch
    }

    /// A voice note's transcript, once heard.
    pub(crate) fn first_transcript(&mut self, topic: &str, transcript: String) {
        let Some(id) = self.run(topic).and_then(|run| run.message.clone()) else {
            return;
        };
        let key = Some(topic.to_owned());
        if let Some(message) = self.message_mut(&key, &id) {
            message.transcript = Some(transcript);
            self.emit_edit(&key, &id);
        }
    }
}

impl Hub {
    /// Shows a new agent's first message in its chat at once, waiting.
    pub(crate) fn show_waiting_first(&self, topic: &str, first: FirstMessage) -> Result<()> {
        let id = self.show_first(Some(topic.to_owned()), first)?;
        let mut state = self.lock();
        let key = Some(topic.to_owned());
        if let Some(message) = state.message_mut(&key, &id) {
            message.receipt = Some(wire::Receipt::Waiting);
            state.emit_edit(&key, &id);
        }
        state.run_mut(topic).message = Some(id);
        drop(state);
        self.changed.notify_all();
        Ok(())
    }
}

/// After a restart, a start that was running ends failed with Retry:
/// its thread and first message are gone.
pub(super) fn restarted_starts(topics: &mut BTreeMap<String, TopicMeta>) {
    let now = crate::app_devices::now_ms();
    for meta in topics.values_mut().filter(|meta| !meta.deleted) {
        if let Some(start) = meta.start.as_mut()
            && start.phase != wire::StartPhase::Failed
        {
            start.phase = wire::StartPhase::Failed;
            start.reason = Some(
                "Vendetta restarted while the agent was starting. Retry starts it without the first message."
                    .into(),
            );
            start.since_ms = now;
            start.retry = true;
        }
        if let Some(launch) = meta.launch.as_mut() {
            launch.in_flight = false;
        }
    }
}
