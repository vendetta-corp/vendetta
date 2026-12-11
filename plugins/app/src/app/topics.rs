//! Chats as devices see them: topics, project groups, teams, and the
//! bindings the router names for each chat.
use super::*;

impl State {
    pub(crate) fn wire_topic(&self, topic: &TopicMeta) -> wire::Topic {
        let (state, name) = parse_name(&topic.name);
        // A starting chat is starting until its agent is ready, or exited once its start failed.
        let state = match &topic.start {
            Some(start) if start.phase == wire::StartPhase::Failed => TopicState::Exited,
            Some(_) => TopicState::Starting,
            // Ready, and the router has not bound it yet: working on its
            // first message, or waiting for the owner's.
            // Its agent exited before the router bound it.
            None if topic.launch.as_ref().is_some_and(|launch| launch.exited) => TopicState::Exited,
            None if topic.launch.is_some() => {
                if self
                    .starts
                    .get(&topic.id)
                    .is_some_and(|run| run.message.is_some())
                {
                    TopicState::Running
                } else {
                    TopicState::Idle
                }
            }
            // The worker's newest state, before the router's name shows it.
            None => self
                .live_states
                .get(&topic.id)
                .map_or(state, |live| live.state),
        };
        // The router names a chat `PROJECT / TITLE` by its project's name.
        let project = topic
            .group
            .as_deref()
            .and_then(|group| self.group_label(group));
        wire::Topic {
            id: topic.id.clone(),
            title: wire::clean_title(name, project.as_deref()),
            state,
            group: topic.group.clone(),
            // The worker's flag, never the chat's name; without a Master,
            // the chat that was its is an ordinary chat.
            master: self.has_master && self.masters.contains(&topic.id),
            manager: self.teams.get(&topic.id).is_some_and(|place| place.manager),
            managers: self.topic_managers(topic),
            read: topic.read.to_string(),
            created_ms: topic.created_ms,
            // The owner's picture, else the one drawn for its conversation.
            avatar: topic.avatar.clone().or_else(|| {
                self.pictures.get(&topic.id).map(|id| wire::Avatar {
                    emoji: None,
                    image: Some(id.clone()),
                    generated: Some(true),
                })
            }),
            tools: if state == TopicState::Running {
                self.tools.get(&topic.id).cloned().unwrap_or_default()
            } else {
                Vec::new()
            },
            subagents: if state == TopicState::Exited {
                Vec::new()
            } else {
                self.subagents.get(&topic.id).cloned().unwrap_or_default()
            },
            pins: self.pins(topic),
            // A new agent joining a team is muted from its start.
            muted: self.chat_muted(&topic.id),
            kept: self.kept.contains(&topic.id),
            ephemeral: self.ephemeral.contains(&topic.id),
            reload_pending: self.reloading.contains(&topic.id),
            stale_ms: self.stale.get(&topic.id).copied(),
            limit_resets_ms: (state == TopicState::Limited)
                .then(|| self.limits.get(&topic.id).copied())
                .flatten(),
            background: (state == TopicState::Running)
                .then(|| self.backgrounds.get(&topic.id))
                .flatten()
                .map(|work| wire::TopicBackground {
                    jobs: work.jobs,
                    since_ms: work.since_ms,
                }),
            // The listing's, which comes with the live state; else the router's.
            turn_started_ms: (state == TopicState::Running)
                .then(|| {
                    self.live_states
                        .get(&topic.id)
                        .and_then(|live| live.turn_started_ms)
                        .or_else(|| self.turns.get(&topic.id).copied())
                })
                .flatten(),
            stopping_ms: self.stopping.get(&topic.id).copied(),
            stale_build: self
                .stale_builds
                .get(&topic.id)
                .map(|stale| wire::StaleBuild {
                    running: stale.running.clone(),
                    installed: stale.installed.clone(),
                }),
            history: self.history.get(&topic.id).copied(),
            ended: (state == TopicState::Exited)
                .then(|| self.ended.get(&topic.id).cloned())
                .flatten(),
            // A new agent's start is never counted down: its Retry stays.
            deletes_ms: topic
                .start
                .is_none()
                .then(|| self.deletes.get(&topic.id).copied())
                .flatten(),
            sandbox: self.sandboxes.get(&topic.id).cloned(),
            worker: self.topic_worker(&topic.id),
            checkout: self.checkouts.get(&topic.id).cloned(),
            declared: self.declared.get(&topic.id).cloned(),
            shared: self.shared.get(&topic.id).cloned(),
            shares: self.shares.get(&topic.id).cloned().unwrap_or_default(),
            start: topic.start.as_ref().map(StartRecord::wire),
            conversation: self.conversations.get(&topic.id).cloned(),
            // A chat its agent's listing does not bind yet, as on a coordinator just
            // started, keeps the key it had: an app carries it over a switch by that.
            fleet_key: self
                .fleet_key(&topic.id)
                .or_else(|| topic.fleet_key.clone()),
        }
    }

    /// A chat's managers' chats, oldest first: the core's teams, else, for a
    /// chat they do not place yet, its agent's listing, else, for a new
    /// agent's chat not bound yet, the manager whose team it joins. A new
    /// member shows under its manager from its first `topic` event.
    fn topic_managers(&self, topic: &TopicMeta) -> Vec<String> {
        let shown = |manager: &String| self.persisted.topics.contains_key(manager);
        if let Some(place) = self.teams.get(&topic.id)
            && !place.managers.is_empty()
        {
            return place
                .managers
                .iter()
                .filter(|m| shown(m))
                .cloned()
                .collect();
        }
        let keys: Vec<&str> = match self.listed_managers.get(&topic.id) {
            Some(listed) => listed.iter().map(String::as_str).collect(),
            None => self.joining(topic).into_iter().collect(),
        };
        let mut managers: Vec<String> = Vec::new();
        for key in keys {
            let hash = vendetta_protocol::reference::conversation_hash(key);
            if let Some(manager) = self.chats.get(&hash)
                && *manager != topic.id
                && shown(manager)
                && !managers.contains(manager)
            {
                managers.push(manager.clone());
            }
        }
        managers
    }

    /// The conversation of the manager whose team a new agent's chat joins,
    /// while the router has not bound it.
    /// Whether chat `id`'s agent is muted now: as the router last reported
    /// it, or a new agent joining a team, muted from its start.
    pub(crate) fn chat_muted(&self, id: &str) -> bool {
        self.muted.contains(id)
            || self
                .persisted
                .topics
                .get(id)
                .is_some_and(|topic| self.joining(topic).is_some())
    }

    fn joining<'a>(&self, topic: &'a TopicMeta) -> Option<&'a str> {
        if self.conversation_keys.contains_key(&topic.id) {
            return None;
        }
        topic
            .launch
            .as_ref()
            .and_then(|launch| launch.managed_by.as_deref())
            .or_else(|| topic.start.as_ref()?.choices["managed_by"].as_str())
            .filter(|key| !key.is_empty())
    }

    /// A chat the router opens for `agent`: its listed managers and muted
    /// flag until the router reports it bound.
    pub(crate) fn listed_for(&mut self, topic: &str, agent: &crate::router::Agent) {
        if !agent.managers.is_empty() {
            self.listed_managers
                .insert(topic.to_owned(), agent.managers.clone());
        }
        if agent.muted {
            self.muted.insert(topic.to_owned());
        }
    }

    /// The `fleet_key` a chat's `topic` carries, which its pushes carry too.
    pub(crate) fn topic_fleet_key(&self, topic: &str) -> Option<String> {
        self.fleet_key(topic).or_else(|| {
            self.persisted
                .topics
                .get(topic)
                .and_then(|meta| meta.fleet_key.clone())
        })
    }

    /// A chat's conversation as every endpoint of the fleet names it: a key
    /// another worker reported is that worker's already; this endpoint's own
    /// is wrapped with its worker's id (on the coordinator's app, the worker
    /// it is relayed through), as any other endpoint sees it.
    fn fleet_key(&self, topic: &str) -> Option<String> {
        let key = self.conversation_keys.get(topic)?;
        let own = self
            .own_worker
            .as_ref()
            .map(|worker| worker.id.as_str())
            .or(self.worker_id.as_deref());
        let fleet = match own {
            Some(own) if vendetta_protocol::worker_identity(key).is_none() => {
                vendetta_protocol::worker_key(own, key).unwrap_or_else(|| key.clone())
            }
            _ => key.clone(),
        };
        Some(vendetta_protocol::reference::conversation_hash(&fleet))
    }

    /// A conversation `key` as every endpoint of the fleet names it, hashed:
    /// `None` for this endpoint's own while its worker's id is unknown.
    pub(crate) fn fleet_hash(&self, key: &str) -> Option<String> {
        if vendetta_protocol::worker_identity(key).is_some() {
            return Some(vendetta_protocol::reference::conversation_hash(key));
        }
        let own = self
            .own_worker
            .as_ref()
            .map(|worker| worker.id.as_str())
            .or(self.worker_id.as_deref())?;
        let fleet = vendetta_protocol::worker_key(own, key)?;
        Some(vendetta_protocol::reference::conversation_hash(&fleet))
    }

    /// Each bound chat keeps its conversation's fleet key, saved once it changes.
    fn remember_fleet_keys(&mut self) {
        let keys: Vec<(String, String)> = self
            .conversation_keys
            .iter()
            .filter_map(|(topic, key)| Some((topic.clone(), self.fleet_hash(key)?)))
            .collect();
        let mut changed = false;
        for (topic, key) in keys {
            if let Some(meta) = self.persisted.topics.get_mut(&topic)
                && meta.fleet_key.as_deref() != Some(key.as_str())
            {
                meta.fleet_key = Some(key);
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a chat's conversation was not saved: {error:#}");
        }
    }

    /// The chat this app still holds for `agent`'s conversation that the router
    /// binds to none: one it bound before its state was reset.
    pub(crate) fn held_for(&self, agent: &crate::router::Agent) -> Option<&TopicMeta> {
        let key = self.fleet_hash(&agent.conversation_key)?;
        self.persisted.topics.values().find(|meta| {
            !meta.deleted
                && meta.start.is_none()
                && meta.launch.is_none()
                && meta.fleet_key.as_deref() == Some(key.as_str())
                && !self.conversation_keys.contains_key(&meta.id)
        })
    }

    /// This worker's id in its coordinator's fleet, while it has one; each
    /// bound chat's `fleet_key` changes with it.
    pub(crate) fn set_worker_id(&mut self, id: Option<String>) {
        if self.worker_id == id {
            return;
        }
        self.worker_id = id;
        self.remember_fleet_keys();
        let mut changed: Vec<String> = self.conversation_keys.keys().cloned().collect();
        changed.sort();
        for topic in changed {
            if let Some(meta) = self.persisted.topics.get(&topic).cloned()
                && !meta.deleted
            {
                self.emit_topic(&meta);
            }
        }
    }

    /// A project group as clients get it: a received shared project is its
    /// own group, named by its project, with its sharer's display name, and
    /// a sandbox project carries its sandbox, as its chats report them.
    pub(crate) fn wire_group(&self, id: &str, project: &str) -> wire::Group {
        let shared = crate::split_shared_project(project);
        let chats: Vec<&String> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted && topic.group.as_deref() == Some(id))
            .map(|topic| &topic.id)
            .collect();
        let shared_by = shared.and_then(|_| {
            chats
                .iter()
                .find_map(|topic| self.shared.get(*topic))
                .map(|shared| shared.by.clone())
                // A received project with no chats yet: its share says who.
                .or_else(|| self.received.get(project).cloned())
        });
        let name = match shared {
            Some((name, _)) => name,
            // Chats is keyed by its name and keeps no other.
            None if project == vendetta_protocol::CHATS => project,
            None => self
                .persisted
                .group_names
                .get(id)
                .map_or(project, String::as_str),
        };
        let sandbox = chats
            .iter()
            .filter_map(|topic| self.sandboxes.get(*topic))
            .find(|sandbox| sandbox.name == name)
            .cloned();
        wire::Group {
            id: id.to_owned(),
            name: name.to_owned(),
            shared_by,
            sandbox,
            project_id: if project == vendetta_protocol::CHATS {
                Some(vendetta_protocol::rpc::projects::CHATS_ID.to_owned())
            } else {
                (shared.is_none() && self.persisted.group_names.contains_key(id))
                    .then(|| project.to_owned())
            },
        }
    }

    /// A group's project as people see it: its record's name, or its key's
    /// label when the key is a name (with its sharer, for a shared one).
    pub(crate) fn group_label(&self, id: &str) -> Option<std::borrow::Cow<'_, str>> {
        // Chats is keyed by its name and keeps no other.
        let chats = self
            .persisted
            .groups
            .get(id)
            .is_some_and(|project| project == vendetta_protocol::CHATS);
        match self.persisted.group_names.get(id).filter(|_| !chats) {
            Some(name) => Some(name.as_str().into()),
            None => self
                .persisted
                .groups
                .get(id)
                .map(|project| crate::project_label(project)),
        }
    }

    /// Remembers the name of a group whose project is a record's id: one the
    /// router names apart from its key. A name-keyed group keeps none.
    pub(crate) fn set_group_name(&mut self, id: &str, project: &str, name: &str) -> bool {
        let shown = crate::project_label(project);
        if crate::split_shared_project(project).is_some() {
            return false;
        }
        // Its own name again, or Chats: a name given before goes.
        if name.is_empty() || name == shown || project == vendetta_protocol::CHATS {
            return self.persisted.group_names.remove(id).is_some();
        }
        self.persisted
            .group_names
            .insert(id.to_owned(), name.to_owned())
            .as_deref()
            != Some(name)
    }

    /// The projects as `list_projects` last listed them: each record's group
    /// named as its record now is.
    pub(crate) fn set_projects(&mut self, projects: &wire::ProjectChoices) -> Result<()> {
        self.project_names = projects
            .projects
            .iter()
            .filter(|project| !project.chats)
            .map(|project| (project.id.clone(), project.name.clone()))
            .collect();
        let named: Vec<(String, String)> = self
            .persisted
            .groups
            .iter()
            .filter_map(|(id, project)| {
                Some((id.clone(), self.project_names.get(project)?.clone()))
            })
            .collect();
        for (id, name) in named {
            self.name_group(&id, &name)?;
        }
        Ok(())
    }

    /// A group named again for its project, its devices told when it changed.
    pub(crate) fn name_group(&mut self, id: &str, name: &str) -> Result<()> {
        let Some(project) = self.persisted.groups.get(id).cloned() else {
            return Ok(());
        };
        if self.set_group_name(id, &project, name) {
            self.save()?;
            let group = self.wire_group(id, &project);
            self.emit(json!({"type": "group", "group": group}));
        }
        Ok(())
    }

    /// Every group the apps list, a project with no chats left included, so it
    /// stays on their projects view. Left out: a shared project whose share
    /// ended and that has no chats, which would read as a project of one's own.
    pub(super) fn wire_groups(&self) -> Vec<wire::Group> {
        self.persisted
            .groups
            .iter()
            .filter(|(id, project)| {
                crate::split_shared_project(project).is_none()
                    || self.received.contains_key(project.as_str())
                    || self
                        .persisted
                        .topics
                        .values()
                        .any(|topic| !topic.deleted && topic.group.as_deref() == Some(id.as_str()))
            })
            .map(|(id, project)| self.wire_group(id, project))
            .collect()
    }

    /// The router's bound chats: references resolve to them, and every
    /// device gets the `topic` event of each chat whose muted or kept flag,
    /// or auto-delete time, changed.
    pub(crate) fn set_chats(&mut self, chats: Vec<BoundChat>) {
        self.chats.clear();
        let mut muted = HashSet::new();
        let mut kept = HashSet::new();
        let mut ephemeral = HashSet::new();
        let mut reloading = HashSet::new();
        let mut deletes = HashMap::new();
        let mut stale = HashMap::new();
        let mut limits = HashMap::new();
        let mut backgrounds = HashMap::new();
        let mut turns = HashMap::new();
        let mut stopping = HashMap::new();
        let mut stale_builds = HashMap::new();
        let mut pictures = HashMap::new();
        let mut ended = HashMap::new();
        let mut sandboxes = HashMap::new();
        let mut workers = HashMap::new();
        let mut key_workers = HashMap::new();
        let mut checkouts = HashMap::new();
        let mut declared = HashMap::new();
        let mut shared = HashMap::new();
        let mut shares = HashMap::new();
        let mut conversations = HashMap::new();
        let mut conversation_keys = HashMap::new();
        let mut masters = HashSet::new();
        let mut locals = HashSet::new();
        let mut listed_managers = HashMap::new();
        let groups_before = self.wire_groups();
        for chat in chats {
            let hash = vendetta_protocol::reference::conversation_hash(&chat.conversation_key);
            if let Some((worker, _)) = vendetta_protocol::worker_identity(&chat.conversation_key) {
                key_workers.insert(chat.topic.clone(), worker.to_owned());
            }
            self.chats.insert(hash.clone(), chat.topic.clone());
            conversations.insert(chat.topic.clone(), hash);
            conversation_keys.insert(chat.topic.clone(), chat.conversation_key.clone());
            if let Some(key) = chat.shared_key.as_ref().filter(|key| !key.is_empty()) {
                self.chats.insert(
                    vendetta_protocol::reference::conversation_hash(key),
                    chat.topic.clone(),
                );
            }
            if chat.muted {
                muted.insert(chat.topic.clone());
            }
            if chat.kept {
                kept.insert(chat.topic.clone());
            }
            if chat.ephemeral {
                ephemeral.insert(chat.topic.clone());
            }
            if chat.reload_pending {
                reloading.insert(chat.topic.clone());
            }
            if chat.master {
                masters.insert(chat.topic.clone());
            }
            if !chat.managers.is_empty() {
                listed_managers.insert(chat.topic.clone(), chat.managers);
            }
            if chat.local {
                locals.insert(chat.topic.clone());
            }
            if let Some(sandbox) = chat.sandbox {
                sandboxes.insert(chat.topic.clone(), sandbox);
            }
            if let Some(worker) = chat.worker {
                workers.insert(chat.topic.clone(), worker);
            }
            if let Some(checkout) = chat.checkout {
                checkouts.insert(chat.topic.clone(), checkout);
            }
            if let Some(file) = chat.declared {
                declared.insert(chat.topic.clone(), file);
            }
            if let Some(from) = chat.shared {
                shared.insert(chat.topic.clone(), from);
            }
            if !chat.shares.is_empty() {
                shares.insert(chat.topic.clone(), chat.shares);
            }
            if let Some(at) = chat.stale_ms {
                stale.insert(chat.topic.clone(), at);
            }
            if let Some(at) = chat.limit_resets_ms {
                limits.insert(chat.topic.clone(), at);
            }
            if let Some(work) = chat.background {
                backgrounds.insert(chat.topic.clone(), work);
            }
            if let Some(at) = chat.turn_started_ms {
                turns.insert(chat.topic.clone(), at);
            }
            if let Some(at) = chat.stopping_ms {
                stopping.insert(chat.topic.clone(), at);
            }
            if let Some(stale) = chat.stale_build {
                stale_builds.insert(chat.topic.clone(), stale);
            }
            if let Some(picture) = chat.picture.filter(|id| crate::app::is_picture(id)) {
                pictures.insert(chat.topic.clone(), picture);
            }
            if let Some(why) = chat.ended {
                ended.insert(chat.topic.clone(), why);
            }
            if let Some(at) = chat.deletes_ms {
                deletes.insert(chat.topic, at);
            }
        }
        let mut changed: HashSet<String> = self
            .muted
            .symmetric_difference(&muted)
            .chain(self.kept.symmetric_difference(&kept))
            .chain(self.ephemeral.symmetric_difference(&ephemeral))
            .chain(self.reloading.symmetric_difference(&reloading))
            .chain(self.masters.symmetric_difference(&masters))
            .chain(self.locals.symmetric_difference(&locals))
            .cloned()
            .collect();
        self.masters = masters;
        self.locals = locals;
        changed.extend(
            self.listed_managers
                .keys()
                .chain(listed_managers.keys())
                .filter(|topic| self.listed_managers.get(*topic) != listed_managers.get(*topic))
                .cloned(),
        );
        self.listed_managers = listed_managers;
        changed.extend(
            self.deletes
                .keys()
                .chain(deletes.keys())
                .filter(|topic| self.deletes.get(*topic) != deletes.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.sandboxes
                .keys()
                .chain(sandboxes.keys())
                .filter(|topic| self.sandboxes.get(*topic) != sandboxes.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.topic_workers
                .keys()
                .chain(workers.keys())
                .filter(|topic| self.topic_workers.get(*topic) != workers.get(*topic))
                .cloned(),
        );
        self.topic_workers = workers;
        self.key_workers = key_workers;
        changed.extend(
            self.checkouts
                .keys()
                .chain(checkouts.keys())
                .filter(|topic| self.checkouts.get(*topic) != checkouts.get(*topic))
                .cloned(),
        );
        self.checkouts = checkouts;
        changed.extend(
            self.declared
                .keys()
                .chain(declared.keys())
                .filter(|topic| self.declared.get(*topic) != declared.get(*topic))
                .cloned(),
        );
        self.muted = muted;
        self.kept = kept;
        self.ephemeral = ephemeral;
        changed.extend(
            self.stale
                .keys()
                .chain(stale.keys())
                .filter(|topic| self.stale.get(*topic) != stale.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.limits
                .keys()
                .chain(limits.keys())
                .filter(|topic| self.limits.get(*topic) != limits.get(*topic))
                .cloned(),
        );
        self.limits = limits;
        changed.extend(
            self.backgrounds
                .keys()
                .chain(backgrounds.keys())
                .filter(|topic| self.backgrounds.get(*topic) != backgrounds.get(*topic))
                .cloned(),
        );
        self.backgrounds = backgrounds;
        changed.extend(
            self.turns
                .keys()
                .chain(turns.keys())
                .filter(|topic| self.turns.get(*topic) != turns.get(*topic))
                .cloned(),
        );
        self.turns = turns;
        changed.extend(
            self.stopping
                .keys()
                .chain(stopping.keys())
                .filter(|topic| self.stopping.get(*topic) != stopping.get(*topic))
                .cloned(),
        );
        self.reloading = reloading;
        self.stale = stale;
        self.stopping = stopping;
        changed.extend(
            self.stale_builds
                .keys()
                .chain(stale_builds.keys())
                .filter(|topic| self.stale_builds.get(*topic) != stale_builds.get(*topic))
                .cloned(),
        );
        self.stale_builds = stale_builds;
        changed.extend(
            self.pictures
                .keys()
                .chain(pictures.keys())
                .filter(|topic| self.pictures.get(*topic) != pictures.get(*topic))
                .cloned(),
        );
        self.pictures = pictures;
        changed.extend(
            self.ended
                .keys()
                .chain(ended.keys())
                .filter(|topic| self.ended.get(*topic) != ended.get(*topic))
                .cloned(),
        );
        self.ended = ended;
        self.deletes = deletes;
        changed.extend(
            self.shared
                .keys()
                .chain(shared.keys())
                .filter(|topic| self.shared.get(*topic) != shared.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.shares
                .keys()
                .chain(shares.keys())
                .filter(|topic| self.shares.get(*topic) != shares.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.conversations
                .keys()
                .chain(conversations.keys())
                .filter(|topic| self.conversations.get(*topic) != conversations.get(*topic))
                .cloned(),
        );
        self.conversations = conversations;
        self.conversation_keys = conversation_keys;
        self.remember_fleet_keys();
        self.remember_workers();
        self.sandboxes = sandboxes;
        self.declared = declared;
        self.shared = shared;
        self.shares = shares;
        // A group's sharer or sandbox follows its chats.
        for group in self.wire_groups() {
            if !groups_before.contains(&group) {
                self.emit(json!({"type": "group", "group": group}));
            }
        }
        let mut changed: Vec<String> = changed.into_iter().collect();
        changed.sort();
        for topic in changed {
            if let Some(meta) = self.persisted.topics.get(&topic).cloned()
                && !meta.deleted
            {
                self.emit_topic(&meta);
            }
        }
    }

    /// The coordinator's worker a chat's agent runs on: another worker's, else,
    /// for a bound chat this endpoint's worker lists as its own, that worker (on
    /// the coordinator's own app, the one it is relayed through), else the one
    /// it last named. Every chat off a coordinator names none.
    fn topic_worker(&self, topic: &str) -> Option<wire::TopicWorker> {
        self.listed_worker(topic).or_else(|| {
            self.in_fleet()
                .then(|| self.persisted.topics.get(topic)?.worker.clone())
                .flatten()
        })
    }

    /// Whether this endpoint is of a coordinator's fleet: a worker that joined
    /// one, or the coordinator's own app.
    fn in_fleet(&self) -> bool {
        self.worker_id.is_some() || self.own_worker.is_some() || !self.worker_ids.is_empty()
    }

    /// The worker the listings name for a chat, as [`Self::topic_worker`].
    fn listed_worker(&self, topic: &str) -> Option<wire::TopicWorker> {
        if let Some(worker) = self.topic_workers.get(topic) {
            return Some(worker.clone());
        }
        // Another worker's chat whose agent the listings lack: still that
        // worker's, once its name is known; its id is never shown as one.
        if let Some(id) = self.key_workers.get(topic) {
            return self.worker_name(id).map(|name| wire::TopicWorker {
                id: id.clone(),
                name: name.to_owned(),
            });
        }
        self.locals
            .contains(topic)
            .then(|| self.own_worker.clone().or_else(|| self.self_worker.clone()))
            .flatten()
    }

    /// Each chat keeps the worker the listings name for it, saved once it
    /// changes: a chat they lack later still names it.
    fn remember_workers(&mut self) {
        let topics: HashSet<&String> = self
            .topic_workers
            .keys()
            .chain(self.key_workers.keys())
            .chain(self.locals.iter())
            .collect();
        let named: Vec<(String, wire::TopicWorker)> = topics
            .into_iter()
            .filter_map(|topic| Some((topic.clone(), self.listed_worker(topic)?)))
            .collect();
        let mut changed = false;
        for (topic, worker) in named {
            if let Some(meta) = self.persisted.topics.get_mut(&topic)
                && meta.worker.as_ref() != Some(&worker)
            {
                meta.worker = Some(worker);
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a chat's worker was not saved: {error:#}");
        }
    }

    /// On a worker's own app with a coordinator, a chat whose agent runs on
    /// another worker of the fleet: read-only here, since only the
    /// coordinator reaches it (docs/app-protocol.md, "Workers").
    pub(crate) fn elsewhere(&self, topic: &str) -> bool {
        let Some(own) = self.worker_id.as_deref() else {
            return false;
        };
        let worker = self.key_workers.get(topic).cloned().or_else(|| {
            self.topic_workers
                .get(topic)
                .or_else(|| {
                    self.persisted
                        .topics
                        .get(topic)
                        .and_then(|meta| meta.worker.as_ref())
                })
                .map(|worker| worker.id.clone())
        });
        worker.is_some_and(|id| id != own)
    }

    /// Worker `id`'s name, as `list_workers` last gave it.
    fn worker_name(&self, id: &str) -> Option<&str> {
        // Both lists are `list_workers`' own order.
        self.worker_ids
            .iter()
            .position(|known| known == id)
            .and_then(|index| self.worker_names.get(index))
            .map(String::as_str)
    }

    /// The fleet's workers, ids and names in `list_workers`' order: a chat
    /// named by a worker whose name changed, or was not known, is told again.
    pub(crate) fn set_worker_names(&mut self, ids: Vec<String>, names: Vec<String>) {
        if self.worker_ids == ids && self.worker_names == names {
            return;
        }
        let before: HashMap<String, Option<String>> = self
            .key_workers
            .iter()
            .map(|(topic, id)| (topic.clone(), self.worker_name(id).map(str::to_owned)))
            .collect();
        self.worker_ids = ids;
        self.worker_names = names;
        self.remember_workers();
        let mut changed: Vec<String> = before
            .into_iter()
            .filter(|(topic, name)| {
                self.key_workers
                    .get(topic)
                    .is_some_and(|id| self.worker_name(id) != name.as_deref())
            })
            .map(|(topic, _)| topic)
            .collect();
        changed.sort();
        for topic in changed {
            if let Some(meta) = self.persisted.topics.get(&topic).cloned()
                && !meta.deleted
            {
                self.emit_topic(&meta);
            }
        }
    }

    /// On the coordinator's own app, a chat of a worker that left or was
    /// removed: no longer the fleet's, so not listed. Joining again with its
    /// identity, the worker has its id back, and its chats return.
    pub(crate) fn worker_gone(&self, topic: &str) -> bool {
        !self.worker_ids.is_empty()
            && self
                .key_workers
                .get(topic)
                .is_some_and(|id| !self.worker_ids.contains(id))
    }

    /// On the coordinator's own app, the worker it is relayed through.
    pub(crate) fn own_worker(&self) -> Option<&wire::TopicWorker> {
        self.own_worker.as_ref()
    }

    /// On the coordinator's own app, the worker it is relayed through; every
    /// bound chat it names changes with it.
    pub(crate) fn set_own_worker(&mut self, worker: Option<wire::TopicWorker>) {
        if self.own_worker == worker {
            return;
        }
        self.own_worker = worker;
        self.remember_fleet_keys();
        self.remember_workers();
        self.emit_locals();
    }

    /// On a worker's own app with a coordinator, this worker, by the id and
    /// name `coordinator_status` gives: its own chats name it, as every
    /// endpoint of the fleet names them (#381).
    pub(crate) fn set_self_worker(&mut self, worker: Option<wire::TopicWorker>) {
        if self.self_worker == worker {
            return;
        }
        self.self_worker = worker;
        self.remember_workers();
        if self.own_worker.is_none() {
            self.emit_locals();
        }
    }

    /// Every live chat of this endpoint's own agents, again, as the worker
    /// they name changed.
    fn emit_locals(&mut self) {
        let mut changed: Vec<String> = self
            .locals
            .iter()
            .filter(|topic| !self.topic_workers.contains_key(*topic))
            .cloned()
            .collect();
        changed.sort();
        for topic in changed {
            if let Some(meta) = self.persisted.topics.get(&topic).cloned()
                && !meta.deleted
            {
                self.emit_topic(&meta);
            }
        }
    }

    /// Who sent a prompt in the owner's place, with the sending agent's chat.
    pub(super) fn wire_origin(&self, origin: &crate::PromptOrigin) -> wire::Origin {
        wire::Origin {
            kind: origin.kind,
            name: origin.name.as_ref().map(|name| match origin.kind {
                wire::OriginKind::Agent => wire::clean_title(name, None),
                _ => name.clone(),
            }),
            topic: origin.conversation_key.as_ref().and_then(|key| {
                self.chats
                    .get(&vendetta_protocol::reference::conversation_hash(key))
                    .cloned()
            }),
            via: origin.via.clone(),
        }
    }

    /// Points each reference at the app chat of its conversation.
    pub(super) fn link_refs(&self, message: &mut wire::Message) {
        for reference in &mut message.refs {
            self.link_ref(reference);
        }
        if let Some(progress) = &mut message.progress {
            self.link_progress(progress);
        }
        if let Some(update) = &mut message.progress_update {
            for change in &mut update.changes {
                if let Some(link) = &mut change.item.link {
                    self.link_ref(link);
                }
            }
        }
    }

    fn link_ref(&self, reference: &mut wire::Ref) {
        reference.topic = vendetta_protocol::reference::parse(&reference.link)
            .and_then(|parsed| self.chats.get(&parsed.hash))
            .cloned();
    }

    /// Points each item's link at the app chat of its conversation.
    pub(super) fn link_progress(&self, progress: &mut wire::Progress) {
        let summary = &mut progress.summary;
        let items = progress
            .phases
            .iter_mut()
            .flat_map(|phase| &mut phase.items)
            .chain(summary.now.as_mut())
            .chain(summary.next.as_mut())
            .chain(summary.last_done.as_mut());
        for item in items {
            if let Some(link) = &mut item.link {
                self.link_ref(link);
            }
        }
    }

    /// Sets every chat's place in a team, and tells devices about each chat
    /// whose place changed.
    /// Each bound chat's state as the worker lists its agent now, by
    /// conversation key: chats whose shown state changes go to devices at
    /// once, ahead of the router's saved rename.
    pub(crate) fn set_live_states(&mut self, states: &HashMap<String, Live>) {
        let live: HashMap<String, Live> = self
            .conversation_keys
            .iter()
            .filter_map(|(topic, key)| Some((topic.clone(), *states.get(key)?)))
            .collect();
        let mut changed: Vec<String> = Vec::new();
        for topic in self.live_states.keys().chain(live.keys()) {
            if self.live_states.get(topic) != live.get(topic) && !changed.contains(topic) {
                changed.push(topic.clone());
            }
        }
        changed.sort();
        let shown = |hub: &Self, topic: &TopicMeta| {
            let topic = hub.wire_topic(topic);
            (topic.state, topic.turn_started_ms)
        };
        let before: Vec<Option<(TopicState, Option<i64>)>> = changed
            .iter()
            .map(|id| {
                self.persisted
                    .topics
                    .get(id)
                    .map(|topic| shown(self, topic))
            })
            .collect();
        self.live_states = live;
        for (id, before) in changed.iter().zip(before) {
            if let Some(topic) = self.persisted.topics.get(id).cloned()
                && !topic.deleted
                && Some(shown(self, &topic)) != before
            {
                self.emit_topic(&topic);
            }
        }
    }

    pub(crate) fn set_teams(&mut self, teams: HashMap<String, Placement>) {
        let changed: Vec<String> = self
            .teams
            .keys()
            .chain(teams.keys())
            .filter(|topic| self.teams.get(*topic) != teams.get(*topic))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.teams = teams;
        for id in changed {
            if let Some(topic) = self.persisted.topics.get(&id).cloned()
                && !topic.deleted
            {
                self.emit_topic(&topic);
            }
        }
    }

    /// The owner's Retry on a chat whose history could not be read: it reads
    /// `retrying` until the router reads it again. Whether the chat changed.
    pub(crate) fn retry_history(&mut self, topic: &str) -> bool {
        if self.history.get(topic) != Some(&wire::TopicHistory::Failed) {
            return false;
        }
        let Some(meta) = self.persisted.topics.get(topic).cloned() else {
            return false;
        };
        self.history
            .insert(topic.to_owned(), wire::TopicHistory::Retrying);
        self.history_retries.push(topic.to_owned());
        self.emit_topic(&meta);
        true
    }

    /// The router's word on a chat's history read: failed, or read. Whether it changed.
    pub(crate) fn set_history_failed(&mut self, topic: &str, failed: bool) -> bool {
        let changed = if failed {
            self.history
                .insert(topic.to_owned(), wire::TopicHistory::Failed)
                != Some(wire::TopicHistory::Failed)
        } else {
            self.history.remove(topic).is_some()
        };
        if !changed {
            return false;
        }
        let Some(meta) = self.persisted.topics.get(topic).cloned() else {
            return false;
        };
        self.emit_topic(&meta);
        true
    }

    /// The chats whose Retry the router takes now.
    pub(crate) fn take_history_retries(&mut self) -> Vec<Destination> {
        std::mem::take(&mut self.history_retries)
            .into_iter()
            .filter_map(|topic| self.destination(Some(&topic)))
            .collect()
    }

    pub(super) fn emit_topic(&mut self, topic: &TopicMeta) {
        let topic = self.wire_topic(topic);
        if topic.pins.is_empty() {
            self.shown_pins.remove(&topic.id);
        } else {
            self.shown_pins.insert(topic.id.clone(), topic.pins.clone());
        }
        self.emit(json!({"type": "topic", "topic": topic}));
    }

    pub(super) fn topic_key_of(&self, update: &crate::Incoming) -> Option<Option<String>> {
        Some(update.destination.thread.clone())
    }

    /// The group of a router project, when there is one.
    pub(crate) fn group_of(&self, project: &str) -> Option<String> {
        self.persisted
            .groups
            .iter()
            .find(|(_, name)| name.as_str() == project)
            .map(|(id, _)| id.clone())
    }

    /// The group of a project another person shares with this one, made
    /// when it has none yet, so it is listed, and an agent can start in it,
    /// before anyone does.
    pub(crate) fn received_group(&mut self, project: &str, by: &str) -> Result<String> {
        let changed = self
            .received
            .insert(project.to_owned(), by.to_owned())
            .as_deref()
            != Some(by);
        if let Some(id) = self.group_of(project) {
            if changed {
                let group = self.wire_group(&id, project);
                self.emit(json!({"type": "group", "group": group}));
            }
            return Ok(id);
        }
        let id = format!("g{}", self.next_id());
        self.persisted.groups.insert(id.clone(), project.into());
        self.save()?;
        let group = self.wire_group(&id, project);
        self.emit(json!({"type": "group", "group": group}));
        Ok(id)
    }

    /// Forgets who shared each project no longer shared with this person.
    pub(crate) fn keep_received(&mut self, projects: &HashSet<String>) {
        self.received
            .retain(|project, _| projects.contains(project));
    }

    pub(crate) fn group(&self, id: &str) -> Option<&str> {
        self.persisted.groups.get(id).map(String::as_str)
    }

    pub(crate) fn topic(&self, id: &str) -> Option<&TopicMeta> {
        self.persisted.topics.get(id).filter(|topic| !topic.deleted)
    }

    /// The exact bound destination for a topic, or the root chat.
    pub(crate) fn destination(&self, topic: Option<&str>) -> Option<Destination> {
        match topic {
            None => Some(Destination {
                channel: CHANNEL.into(),
                thread: None,
                group: None,
            }),
            Some(id) => self.topic(id).map(|topic| Destination {
                channel: CHANNEL.into(),
                thread: Some(topic.id.clone()),
                group: topic.group.clone(),
            }),
        }
    }

    /// How far the chat's agent is through its Progress, as its summary counts.
    pub(crate) fn todo(&self, topic: &str) -> Option<wire::TodoProgress> {
        self.progress.get(topic).map(|progress| wire::TodoProgress {
            done: progress.summary.done,
            total: progress.summary.total,
        })
    }
}

/// A notice's title and subtitle: the chat as the apps title it, its project
/// beneath; the root chat is Vendetta.
pub(super) fn titled(state: &State, topic: Option<&str>) -> (String, Option<String>) {
    match topic.and_then(|id| state.topic(id)) {
        Some(meta) => {
            let project = meta
                .group
                .as_deref()
                .and_then(|group| state.group_label(group))
                .map(std::borrow::Cow::into_owned);
            (state.wire_topic(meta).title, project)
        }
        None => ("Vendetta".into(), None),
    }
}
