//! New agents' chats, opened on Create before the agent starts: each start's
//! phase as the chat shows it (`wire::Start`), the launch the router binds
//! the agent by, and the first message shown at once.
use super::*;
use vendetta_protocol::rpc::conversation::GivenRow;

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
    /// What its place is made with first: the step it is on, of these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// Where it goes, and the kind of the run made for it
    /// ([`State::start_place`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<wire::RunKind>,
    /// The worker's `create_agent` arguments without the first message.
    pub choices: Value,
}

/// What a chat's launch started, kept until the router bound its agent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LaunchRecord {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_key: Option<String>,
    /// The worker was asked to start it, and did not refuse.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
    /// Why the launch's receipt named no process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// Its agent is listed no more, and the router never bound it: the chat
    /// reads exited, and not connected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exited: bool,
    /// The conversation of the manager whose team it joins: the chat shows
    /// under that manager's, muted, until bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// The conversation the chat showed as this launch began: an earlier
    /// launch's, which this one takes over from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

impl LaunchRecord {
    /// Whether `bound`, the conversation the router shows in the chat, is this
    /// launch's: any but the one it takes over from.
    fn bound(&self, bound: Option<&String>) -> bool {
        bound.is_some() && bound != self.replaces.as_ref()
    }

    /// Whether `agent` runs in the pane this launch made, on whichever computer that is: by
    /// its key, since those of the computer the app is relayed through carry no `worker`.
    fn shows(&self, agent: &crate::router::Agent) -> bool {
        let Some(pane) = self.pane.as_deref().filter(|pane| !pane.is_empty()) else {
            return false;
        };
        let computer = |key| vendetta_protocol::worker_identity(key).map(|(id, _)| id);
        computer(&agent.process_key) == self.process_key.as_deref().and_then(computer)
            && match &agent.worker {
                Some(worker) => worker.pane == pane,
                None => agent.pane == pane && agent.server_key == self.server_key,
            }
    }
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
    /// Its first message is saved on its computer, under the chat's id: it goes from there.
    pub saved: bool,
    /// The process before this one began the start.
    pub restarted: bool,
    /// A voice note still to transcribe, before the first message goes.
    pub voice: Option<Vec<u8>>,
    /// The start's thread is running.
    pub running: bool,
    /// The chat was deleted: the thread stops and deletes what it started.
    pub cancelled: bool,
}

impl Run {
    /// The first message, where only this process has it.
    pub(crate) fn unsaved(&self) -> Option<Prepared> {
        self.first.clone().filter(|_| !self.saved)
    }
}

impl StartRecord {
    pub(crate) fn wire(&self) -> wire::Start {
        wire::Start {
            phase: self.phase,
            reason: self.reason.clone(),
            since_ms: self.since_ms,
            retry: self.retry,
            manager: self.manager,
            step: self.step.clone(),
            steps: self.steps.clone(),
            place: self.place.clone(),
            run: self.run.clone(),
        }
    }
}

impl State {
    pub(crate) fn start_of(&self, topic: &str) -> Option<&StartRecord> {
        self.persisted.topics.get(topic)?.start.as_ref()
    }

    /// The permanent id of a chat's agent, which it carries from its launch
    /// (`create_agent`'s `chat`): made with the chat.
    pub(crate) fn agent_chat(&mut self, topic: &str) -> Result<String> {
        if let Some(id) = self
            .persisted
            .topics
            .get(topic)
            .and_then(|it| it.chat.clone())
        {
            return Ok(id);
        }
        let id = vendetta_protocol_rt::process::uuid()?;
        self.update_topic(topic, |meta| meta.chat = Some(id.clone()))?;
        Ok(id)
    }

    pub(crate) fn launch_of(&self, topic: &str) -> Option<&LaunchRecord> {
        self.persisted.topics.get(topic)?.launch.as_ref()
    }

    /// The chats whose start is not over.
    pub(crate) fn begun(&self) -> Vec<String> {
        let topics = self.persisted.topics.values().filter(|meta| !meta.deleted);
        topics
            .filter(|meta| {
                let start = meta.start.as_ref();
                start.is_some_and(|start| start.phase != wire::StartPhase::Failed)
            })
            .map(|meta| meta.id.clone())
            .collect()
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

    pub(super) fn update_topic(
        &mut self,
        topic: &str,
        change: impl FnOnce(&mut TopicMeta),
    ) -> Result<()> {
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
                (start.step, start.steps) = (None, Vec::new());
                start.reason = reason;
                start.retry = retry && phase == wire::StartPhase::Failed;
            }
        })
    }

    /// The conversation the router shows in a chat.
    pub(crate) fn bound_conversation(&self, topic: &str) -> Option<String> {
        self.conversation_keys.get(topic).cloned()
    }

    /// The job making its place first moved.
    pub(crate) fn set_step(
        &mut self,
        topic: &str,
        step: Option<String>,
        steps: Vec<String>,
    ) -> Result<()> {
        self.update_topic(topic, |meta| {
            if let Some(start) = meta.start.as_mut() {
                (start.step, start.steps) = (step, steps);
            }
        })
    }

    /// Where a launch goes by the worker's `answer`, and the kind of the run
    /// it makes: another worker or a sandbox as the chats there name it, a run
    /// once it has a name; nothing for this computer's own.
    pub(crate) fn start_place(&self, answer: &Value) -> (Option<String>, Option<wire::RunKind>) {
        let place = answer["place"].as_str().or(answer["sandbox"].as_str());
        let run: Option<wire::RunKind> = serde_json::from_value(answer["run"].clone()).ok();
        let place = place.filter(|place| *place != vendetta_protocol::rpc::projects::HOST);
        let place = place.and_then(|place| match &run {
            Some(run) => {
                let name = place.rsplit('/').next().unwrap_or(place);
                (name != run.kind).then(|| name.to_owned())
            }
            None if place.contains('/') || self.worker_names.iter().any(|name| name == place) => {
                Some(place.to_owned())
            }
            // This worker's own sandbox.
            None => Some(
                match self.own_worker.as_ref().or(self.self_worker.as_ref()) {
                    Some(own) => format!("{}/{place}", own.name),
                    None => place.to_owned(),
                },
            ),
        });
        (place, run)
    }

    /// The worker placed the launch: a run being made has its name now.
    pub(crate) fn set_start_place(&mut self, topic: &str, answer: &Value) -> Result<()> {
        let (place, run) = self.start_place(answer);
        self.update_topic(topic, |meta| {
            if let Some(start) = meta.start.as_mut() {
                (start.place, start.run) = (place, run);
            }
        })
    }

    /// Its place has this name: Retry asks for it.
    pub(crate) fn set_place(&mut self, topic: &str, place: Value) -> Result<()> {
        self.update_topic(topic, |meta| {
            if let Some(start) = meta.start.as_mut() {
                start.choices["place"] = place;
            }
        })
    }

    /// The agent is ready: the chat shows its own state from now on. One the
    /// router bound while it started is done with its launch.
    pub(crate) fn end_start(&mut self, topic: &str) -> Result<()> {
        let bound = self.bound_conversation(topic);
        self.update_topic(topic, |meta| {
            meta.start = None;
            if meta
                .launch
                .as_ref()
                .is_some_and(|launch| launch.bound(bound.as_ref()))
            {
                meta.launch = None;
            }
        })
    }

    pub(crate) fn set_launch(&mut self, topic: &str, launch: Option<LaunchRecord>) -> Result<()> {
        self.update_topic(topic, |meta| meta.launch = launch)?;
        self.sync_log(topic);
        Ok(())
    }

    /// Opens a new agent's chat in its project's group, starting.
    pub(crate) fn open_chat(
        &mut self,
        project: &str,
        name: Option<&str>,
        title: &str,
        record: StartRecord,
        launch: LaunchRecord,
        chat: String,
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
            chat: Some(chat),
            launch: Some(launch),
            fleet_key: None,
            made_for: None,
            worker: None,
            place: None,
            picture: None,
            unread: Vec::new(),
            master: false,
            muted: false,
            snoozed_until_ms: None,
            settled: None,
            pr_settled: None,
            woke_at_ms: None,
            last_active_ms: None,
            group_chat: None,
        };
        self.persisted.topics.insert(id.clone(), topic.clone());
        self.save()?;
        self.emit_topic(&topic);
        self.sync_log(&id);
        Ok(id)
    }

    /// The chat opened for an agent the router would give one: the one whose launch's
    /// receipt names its process, which an agent that can't say its chat's id is known by,
    /// else the one whose id it carries, at once in the receipt's own pane: where a script
    /// runs the harness, the receipt names the script.
    pub(crate) fn opened_for(&self, agent: &crate::router::Agent) -> crate::Opened {
        let launched = || {
            let topics = self.persisted.topics.values().filter(|meta| !meta.deleted);
            topics.filter_map(|meta| Some((meta, meta.launch.as_ref()?)))
        };
        let started = launched()
            .find(|(_, launch)| launch.process_key.as_deref() == Some(agent.process_key.as_str()));
        let carried = || {
            let chat = agent.chat.as_ref()?;
            launched().find(|(meta, _)| meta.chat.as_ref() == Some(chat))
        };
        let destination = |meta: &TopicMeta| Destination {
            channel: CHANNEL.into(),
            thread: Some(meta.id.clone()),
            group: meta.group.clone(),
        };
        if let Some((meta, _)) = started {
            crate::Opened::Bind(destination(meta))
        } else if let Some((meta, launch)) = carried() {
            // What the agent starts inherits its id.
            match &launch.process_key {
                Some(started) if !launch.shows(agent) => crate::Opened::BindAfter {
                    destination: destination(meta),
                    started: started.clone(),
                },
                _ => crate::Opened::Bind(destination(meta)),
            }
        } else if let Some(meta) = self.held_for(agent) {
            crate::Opened::Adopt(destination(meta))
        } else if launched().any(|(meta, launch)| self.may_have_begun(meta, launch, agent)) {
            crate::Opened::Unsure
        } else {
            crate::Opened::None
        }
    }

    /// Whether `agent` may be what the launch of `meta` began at another person's, which takes no
    /// id of a chat: only the launch's receipt says whose it is.
    fn may_have_begun(
        &self,
        meta: &TopicMeta,
        launch: &LaunchRecord,
        agent: &crate::router::Agent,
    ) -> bool {
        let launching = meta
            .start
            .as_ref()
            .is_some_and(|start| start.phase == wire::StartPhase::Launching);
        let project = crate::project_key(agent);
        launching
            && launch.asked
            && launch.process_key.is_none()
            && crate::split_shared_project(project).is_some()
            && meta.group.is_some()
            && meta.group == self.group_of(project)
    }

    /// Chats the router bound: what they were made for is known by that, and
    /// their launch has done its work, but one still starting keeps it, for
    /// Retry to find what it began.
    pub(crate) fn launches_bound(&mut self, chats: &[BoundChat]) {
        let mut changed = false;
        for chat in chats {
            if let Some(meta) = self.persisted.topics.get_mut(&chat.topic) {
                changed |= meta.made_for.take().is_some();
            }
            if let Some(meta) = self.persisted.topics.get_mut(&chat.topic)
                && meta.start.is_none()
                && meta
                    .launch
                    .as_ref()
                    .is_some_and(|launch| launch.bound(Some(&chat.conversation_key)))
            {
                meta.launch = None;
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a bound chat was not saved: {error:#}");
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

    /// Which row of the message log an owner's message is, or that it is none.
    pub(crate) fn input_row(&mut self, topic: &Option<String>, id: &str, row: Option<&GivenRow>) {
        let Some(message) = self
            .message_mut(topic, id)
            .filter(|message| message.from == Sender::Owner)
        else {
            return;
        };
        let sources: Vec<String> = row.iter().map(|row| row.source.clone()).collect();
        let said: Vec<i64> = row.iter().map(|row| row.ts_ms).collect();
        // Named again for another try, it keeps the time it has.
        let known = message.sources == sources && (message.said == said || said == [0]);
        if !known {
            message.sources = sources;
            message.said = said;
            self.emit_edit(topic, id);
        }
    }

    /// The chat's first message, by what the message log is to call it.
    pub(crate) fn first_row(&mut self, hub: &Hub, topic: &str, row: Option<&GivenRow>) {
        if let Some(id) = self.run(topic).and_then(|run| run.message.clone()) {
            let topic = Some(topic.to_owned());
            self.input_row(&topic, &id, row);
            hub.note_sent(self, &topic, &id);
        }
    }

    /// The server's own line in a chat, as an agent message.
    pub(crate) fn notice(&mut self, topic: &str, text: &str) {
        let id = self.next_id();
        let mut message = wire::Message::new(
            id.to_string(),
            Some(topic.to_owned()),
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.quiet = self.chat_muted(topic);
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
        // It never has a row: unsaid, it would go as the chat gets its `log`.
        message.sources = vec![String::new()];
        self.push_message(message);
        id
    }

    /// Deletes a starting chat at once, as a deleted topic goes.
    /// The starting chats, failed ones too, for the owner's `starts`: each
    /// with its name, group, and where its start is.
    pub(crate) fn starts(&self) -> Vec<Value> {
        self.persisted
            .topics
            .values()
            .filter(|meta| !meta.deleted && (meta.start.is_some() || meta.launch.is_some()))
            .map(|meta| {
                let start = meta.start.as_ref();
                json!({"topic": meta.id, "name": meta.name, "group": meta.group,
                    "created_ms": meta.created_ms,
                    "phase": start.map(|start| start.phase),
                    "reason": start.and_then(|start| start.reason.clone())})
            })
            .collect()
    }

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
        self.drop_messages(topic);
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

/// A start in a project shared with this person whose chat an older build
/// opened in a group of its own keyed by the project's name, which no agent
/// of theirs binds: it moves to the shared project's group, as a start opens
/// now, and the group it leaves empty goes.
pub(super) fn misplaced_starts(persisted: &mut super::Persisted) {
    let mut emptied = std::collections::BTreeSet::new();
    for meta in persisted.topics.values_mut() {
        let Some(start) = meta.start.as_ref() else {
            continue;
        };
        let (Some(person), Some(project)) = (
            start.choices["person"].as_str(),
            start.choices["project"].as_str(),
        ) else {
            continue;
        };
        let Some(group) = meta.group.clone() else {
            continue;
        };
        if persisted.groups.get(&group).map(String::as_str) != Some(project) {
            continue;
        }
        let shared = crate::shared_project(person, project);
        let Some(into) = persisted
            .groups
            .iter()
            .find(|(_, key)| **key == shared)
            .map(|(id, _)| id.clone())
        else {
            continue;
        };
        meta.group = Some(into);
        emptied.insert(group);
    }
    for group in emptied {
        let held = persisted
            .topics
            .values()
            .any(|meta| meta.group.as_deref() == Some(group.as_str()));
        if !held && !persisted.group_names.contains_key(&group) {
            persisted.groups.remove(&group);
        }
    }
}
