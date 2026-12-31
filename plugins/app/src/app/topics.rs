//! Chats as devices see them: topics, project groups, teams, and the
//! bindings the router names for each chat.
use super::{log::is_shared, *};

impl State {
    pub(crate) fn wire_topic(&self, topic: &TopicMeta) -> wire::Topic {
        let (_, name) = parse_name(&topic.name);
        let state = self.topic_state(topic);
        let place = self.placement(topic);
        // The router names a chat `PROJECT / TITLE` by its project's name.
        let project = topic
            .group
            .as_deref()
            .and_then(|group| self.group_label(group));
        let log = self.topic_log(&topic.id);
        let is_shared = log.as_ref().is_some_and(|log| is_shared(&log.worker));
        let (shared_log, log) = if is_shared { (log, None) } else { (None, log) };
        wire::Topic {
            log,
            shared_log,
            id: topic.id.clone(),
            title: match &topic.group_chat {
                Some(group) => group.group.title().to_owned(),
                None => wire::clean_title(name, project.as_deref()),
            },
            state,
            group: topic.group.clone(),
            // The worker's flag, never the chat's name; without a Master,
            // the chat that was its is an ordinary chat.
            master: self.has_master && self.masters.contains(&topic.id),
            manager: place.manager,
            team_updates: place.team_updates,
            managers: place.managers,
            team_member: self.team_member(topic, state),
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
            running_jobs: match state {
                TopicState::Exited => 0,
                _ => (self.live_states.get(&topic.id)).map_or(0, |live| live.running_jobs),
            },
            // The listing's, which comes with the live state; else the router's.
            turn_started_ms: (state == TopicState::Running)
                .then(|| {
                    self.live_states
                        .get(&topic.id)
                        .and_then(|live| live.turn_started_ms)
                        .or_else(|| self.turns.get(&topic.id).copied())
                })
                .flatten(),
            permission_mode: self
                .live_states
                .get(&topic.id)
                .and_then(|live| live.permission_mode.clone()),
            headless: (state != TopicState::Exited)
                && (self.live_headless.contains(&topic.id)
                    || self
                        .live_states
                        .get(&topic.id)
                        .is_some_and(|live| live.headless)),
            choice_ms: self
                .live_states
                .get(&topic.id)
                .and_then(|live| live.choice_ms),
            compacting_ms: (state != TopicState::Exited)
                .then(|| self.live_states.get(&topic.id)?.compacting_ms)
                .flatten(),
            stopping_ms: self.stopping.get(&topic.id).copied(),
            stale_build: self
                .stale_builds
                .get(&topic.id)
                .map(|stale| wire::StaleBuild {
                    running: stale.running.clone(),
                    installed: stale.installed.clone(),
                }),
            deletion: self.waiting_deletions.get(&topic.id).cloned(),
            lacks: self.topic_lacks(topic),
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
            fleet_key: self.topic_fleet_key(&topic.id),
            provider: self.providers.get(&topic.id).cloned(),
            snoozed_until_ms: topic.snoozed_until_ms,
            settled: topic.settled,
            git: self.git.get(&topic.id).copied(),
            group_chat: self.group_now(topic),
        }
    }

    /// The member an idle manager's team waits for or works through, with its chat.
    fn team_member(&self, topic: &TopicMeta, state: TopicState) -> Option<wire::TopicMember> {
        use vendetta_protocol::State as Agent;
        if !state.turn_ended() {
            return None;
        }
        let member = self.live_states.get(&topic.id)?.team_member.as_ref()?;
        Some(wire::TopicMember {
            topic: self.member_chat(member),
            state: match member.state {
                Agent::Approval => TopicState::Approval,
                Agent::Input => TopicState::Question,
                Agent::Running => TopicState::Running,
                _ => TopicState::Unknown,
            },
            text: member.text.clone(),
        })
    }

    fn member_chat(&self, member: &vendetta_protocol::agent::TeamMember) -> Option<String> {
        let chat = self.chats.get(member.conversation_key.as_ref()?)?;
        (self.persisted.topics.contains_key(chat) && !self.hidden(chat)).then(|| chat.clone())
    }

    /// The chat of the member each manager's team waits for or works through.
    fn member_chats(&self) -> HashMap<String, String> {
        let teams = self.live_states.iter();
        teams
            .filter_map(|(topic, live)| {
                let member = live.team_member.as_ref()?;
                Some((topic.clone(), self.member_chat(member)?))
            })
            .collect()
    }

    /// A chat's state as devices see it: a starting chat is starting until
    /// its agent is ready, then the worker's newest state before the router's
    /// name shows it.
    pub(crate) fn topic_state(&self, topic: &TopicMeta) -> TopicState {
        if let Some(group) = &topic.group_chat {
            return Self::group_state(group);
        }
        let (state, _) = parse_name(&topic.name);
        // A starting chat is starting until its agent is ready, or exited once its start failed.
        match &topic.start {
            Some(start) if start.phase == wire::StartPhase::Failed => TopicState::Exited,
            Some(_) => TopicState::Starting,
            // Its Stop is confirmed, before a listing or the router's name says so.
            None if self.stopped.contains_key(&topic.id) => TopicState::Exited,
            None if self.unconnected(topic) => TopicState::Exited,
            // Ready, and the router has not bound it yet: working on its
            // first message, or waiting for the owner's.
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
        }
    }

    /// A chat's place in a team as devices see it: what the listings and the
    /// teams say now, and, while they cannot say (#915), what was last shown.
    /// They cannot until the teams are read, nor for a manager [`Self::away`]
    /// whose team the teams lack. A release from a team the teams still name
    /// stands.
    pub(super) fn placement(&self, topic: &TopicMeta) -> Placement {
        let read = self.teams.get(&topic.id);
        let mut place = Placement {
            manager: read.is_some_and(|place| place.manager),
            team_updates: read.and_then(|place| place.team_updates),
            managers: self.listed_place(topic),
        };
        let Some(kept) = &topic.place else {
            return place;
        };
        if kept.manager && !place.manager && (!self.teams_read || self.away(topic)) {
            place.manager = true;
            place.team_updates = kept.team_updates;
        }
        for id in &kept.managers {
            let Some(manager) = self.persisted.topics.get(id) else {
                continue;
            };
            if !manager.deleted
                && !self.hidden(id)
                && !place.managers.contains(id)
                && !self.teams.get(id).is_some_and(|place| place.manager)
                && (!self.teams_read || self.away(manager))
            {
                place.managers.push(id.clone());
            }
        }
        place
    }

    /// Whether a chat's host is out of reach: the listings lack it, and its
    /// worker is another one not known to be linked. The listings alone lack
    /// an agent long exited too.
    pub(super) fn away(&self, topic: &TopicMeta) -> bool {
        let Some(worker) = &topic.worker else {
            return false;
        };
        // A worker read to have joined no coordinator, or left it, has no
        // other host. The coordinator's app never reads one.
        if self.worker_read && self.worker_id.is_none() {
            return false;
        }
        !self.topic_workers.contains_key(&topic.id)
            && !self.locals.contains(&topic.id)
            && self.own_id() != Some(worker.id.as_str())
            && !self
                .workers
                .iter()
                .any(|at| at.id == worker.id && at.state == wire::WorkerState::Linked)
    }

    /// A chat's managers' chats, as [`Self::placement`] gives them.
    pub(super) fn topic_managers(&self, topic: &TopicMeta) -> Vec<String> {
        self.placement(topic).managers
    }

    /// Every chat's [`Self::placement`], by chat.
    pub(super) fn placements_shown(&self) -> HashMap<String, Placement> {
        self.persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
            .map(|topic| (topic.id.clone(), self.placement(topic)))
            .collect()
    }

    /// Each chat keeps the place shown for it, saved once it changes. Nothing
    /// is kept before the teams are read: what shows then may be incomplete.
    fn remember_places(&mut self, shown: &HashMap<String, Placement>) {
        if !self.teams_read {
            return;
        }
        let mut changed = false;
        for meta in self.persisted.topics.values_mut() {
            let Some(place) = shown.get(&meta.id) else {
                continue;
            };
            let place = (*place != Placement::default()).then(|| place.clone());
            if meta.place != place {
                meta.place = place;
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a chat's place in a team was not saved: {error:#}");
        }
    }

    /// A chat's managers' chats, oldest first: the core's teams, else, for a
    /// chat they do not place yet, its agent's listing, else, for a new
    /// agent's chat not bound yet, the manager whose team it joins. A new
    /// member shows under its manager from its first `topic` event.
    fn listed_place(&self, topic: &TopicMeta) -> Vec<String> {
        let shown =
            |manager: &String| self.persisted.topics.contains_key(manager) && !self.hidden(manager);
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
            if let Some(manager) = self.chats.get(key)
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

    /// Whether a message of chat `topic` is quiet: `quiet` says its turn is,
    /// and a muted chat's messages always are (never unread, never pushed).
    pub(crate) fn quiet_in(&self, topic: Option<&str>, quiet: bool) -> bool {
        quiet || topic.is_some_and(|id| self.chat_muted(id))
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

    /// The `fleet_key` a chat's `topic` carries, which its pushes carry too: its
    /// conversation's [`place_hash`](vendetta_protocol::reference::place_hash).
    /// While that is not known, as before a listing binds the chat or this
    /// worker's id is read, the one it had: an app carries it over a switch by
    /// that.
    pub(crate) fn topic_fleet_key(&self, topic: &str) -> Option<String> {
        let key = self.conversation_keys.get(topic);
        let kept = || self.persisted.topics.get(topic)?.fleet_key.clone();
        key.and_then(|key| self.place_hash(key))
            .or_else(kept)
            .or_else(|| Some(vendetta_protocol::reference::place_hash(key?, None)))
    }

    /// The name of the conversation `key` in its own place: `None` for this
    /// endpoint's own while its worker's id is not read yet.
    pub(super) fn place_hash(&self, key: &str) -> Option<String> {
        let own = self.own_id();
        (own.is_some() || self.worker_read || vendetta_protocol::worker_identity(key).is_some())
            .then(|| vendetta_protocol::reference::place_hash(key, own))
    }

    /// Whether a link's `hash` names the conversation of `entry`, a listed
    /// one or a chat as the router saved it.
    pub(crate) fn names(&self, entry: &Value, hash: &str) -> bool {
        vendetta_protocol::reference::names_entry(entry, self.own_id(), hash)
    }

    /// This endpoint's worker's id: none on the coordinator's app, whose keys
    /// all say theirs.
    pub(crate) fn own_id(&self) -> Option<&str> {
        self.worker_id.as_deref()
    }

    /// The very chat a client names by its `fleet_key`.
    pub(crate) fn chat_with_fleet_key(&self, fleet_key: &str) -> Option<&String> {
        self.conversation_keys.keys().find(|topic| {
            self.topic(topic).is_some()
                && !self.hidden(topic)
                && self.topic_fleet_key(topic).as_deref() == Some(fleet_key)
        })
    }

    /// The chat a link's `hash` opens, for a link written in chat `from`.
    /// Opening only: what acts on a chat's agent finds it by its own key, as
    /// the hash also names the session's copies in other places.
    pub(crate) fn linked_chat(&self, hash: &str, from: Option<&str>) -> Option<&String> {
        let key = |topic: &str| self.conversation_keys.get(topic).map(String::as_str);
        let named = self.links.get(&hash.to_ascii_lowercase())?;
        self.opened(
            named.iter().filter_map(|topic| Some((topic, key(topic)?))),
            from.and_then(key),
        )
    }

    /// Which of `chats`, each with its conversation's key, a link written in
    /// the conversation `from` opens: one the apps show.
    pub(crate) fn opened<'c>(
        &self,
        chats: impl IntoIterator<Item = (&'c String, &'c str)>,
        from: Option<&str>,
    ) -> Option<&'c String> {
        let shown = chats.into_iter().filter_map(|(topic, key)| {
            let meta = self.topic(topic).filter(|_| !self.key_hidden(key))?;
            Some((topic, key, self.topic_state(meta) != TopicState::Exited))
        });
        vendetta_protocol::reference::opened(shown, from)
    }

    /// The chats each link's hash may name, and each bound chat's fleet key,
    /// saved once it changes: read again when the chats or this endpoint's
    /// worker change.
    fn remember_fleet_keys(&mut self) {
        let mut bound: Vec<(&String, &String)> = self
            .link_keys
            .iter()
            .flat_map(|(topic, keys)| keys.iter().map(move |key| (topic, key)))
            .collect();
        bound.sort();
        let mut links: HashMap<String, Vec<String>> = HashMap::with_capacity(bound.len());
        for (topic, key) in bound {
            for hash in vendetta_protocol::reference::hashes_here(key, self.own_id()) {
                let named = links.entry(hash).or_default();
                if named.last() != Some(topic) {
                    named.push(topic.clone());
                }
            }
        }
        self.links = links;
        let keys: Vec<(String, String)> = self
            .conversation_keys
            .iter()
            .filter_map(|(topic, key)| Some((topic.clone(), self.place_hash(key)?)))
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

    /// A chat a listing marked the Master's stays the Master's once its
    /// conversation is listed no more, as one that exited before its first
    /// message, which leaves the history nothing: `masters` gains each kept
    /// mark, and each new mark is saved.
    fn remember_masters(&mut self, masters: &mut HashSet<String>) {
        let mut changed = false;
        for meta in self.persisted.topics.values_mut() {
            if masters.contains(&meta.id) && !meta.master {
                meta.master = true;
                changed = true;
            } else if meta.master {
                masters.insert(meta.id.clone());
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a Master's chat was not saved: {error:#}");
        }
    }

    /// Each chat keeps the picture shown for it, saved once it changes.
    fn remember_pictures(&mut self) {
        let mut changed = false;
        for meta in self.persisted.topics.values_mut() {
            let shown = self.pictures.get(&meta.id);
            if meta.picture.as_ref() != shown {
                meta.picture = shown.cloned();
                changed = true;
            }
        }
        if changed && let Err(error) = self.save() {
            eprintln!("app: a chat's picture was not saved: {error:#}");
        }
    }

    /// The chat this app still holds for `agent`'s conversation that the router
    /// binds to none: one it bound before its state was reset, or had made and
    /// was killed before it bound it.
    pub(crate) fn held_for(&self, agent: &crate::router::Agent) -> Option<&TopicMeta> {
        let key = self.place_hash(&agent.conversation_key);
        let made = |meta: &TopicMeta| {
            let key = meta.made_for.as_deref();
            key.is_some_and(|key| agent.was_listed_as(key))
        };
        self.persisted.topics.values().find(|meta| {
            !meta.deleted
                && meta.start.is_none()
                && meta.launch.is_none()
                && (made(meta) || key.is_some() && meta.fleet_key == key)
                && !self.conversation_keys.contains_key(&meta.id)
        })
    }

    /// This worker's id in its coordinator's fleet as just read, `None` once it
    /// has joined none or left; each bound chat's `fleet_key` changes with it.
    pub(crate) fn set_worker_id(&mut self, id: Option<String>) {
        if self.worker_read && self.worker_id == id {
            return;
        }
        let before: HashMap<String, Option<String>> = self
            .conversation_keys
            .keys()
            .map(|topic| (topic.clone(), self.topic_fleet_key(topic)))
            .collect();
        self.hold_list();
        let places = self.placements_shown();
        self.worker_id = id;
        self.worker_read = true;
        // Left the coordinator, no chat's host is out of reach.
        self.places_moved(&places);
        self.remember_fleet_keys();
        let mut changed: Vec<String> = self
            .conversation_keys
            .keys()
            .filter(|topic| {
                before.get(*topic).and_then(Option::as_ref) != self.topic_fleet_key(topic).as_ref()
            })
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
        self.release_list();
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
        let from = shared.and_then(|_| {
            chats
                .iter()
                .find_map(|topic| self.shared.get(*topic))
                // A received project with no chats yet: its share says who, and whether they answer.
                .or_else(|| self.received.get(project))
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
            shared_by: from.map(|from| from.by.clone()),
            shared_state: from.map(|from| from.state),
            sandbox,
            project_id: if project == vendetta_protocol::CHATS {
                Some(vendetta_protocol::rpc::projects::CHATS_ID.to_owned())
            } else {
                (shared.is_none() && self.persisted.group_names.contains_key(id))
                    .then(|| project.to_owned())
            },
        }
    }

    /// A group's project as the router names its chats by: its record's name,
    /// or its key's label when the key is a name.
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

    /// A group's title, as every list has it.
    pub(crate) fn group_title(&self, id: &str) -> Option<String> {
        let project = self.persisted.groups.get(id)?;
        Some(self.wire_group(id, project).title())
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

    /// Group `id` is Chats, as the router keeps it: one keyed otherwise (a
    /// person's Chats sandbox's record from before it was Chats) takes Chats'
    /// key and drops the name it had; another group keyed Chats gives it its
    /// chats and goes. Devices are told what changed.
    pub(crate) fn become_chats(&mut self, id: &str) -> Result<()> {
        let chats = vendetta_protocol::CHATS;
        let renamed = self.persisted.group_names.remove(id).is_some();
        let rekeyed = self
            .persisted
            .groups
            .insert(id.to_owned(), chats.to_owned())
            .is_some_and(|before| before != chats);
        let others: Vec<String> = self
            .persisted
            .groups
            .iter()
            .filter(|(other, project)| other.as_str() != id && project.as_str() == chats)
            .map(|(other, _)| other.clone())
            .collect();
        if !renamed && !rekeyed && others.is_empty() {
            return Ok(());
        }
        let mut moved = Vec::new();
        for topic in self.persisted.topics.values_mut() {
            if topic
                .group
                .as_deref()
                .is_some_and(|g| others.iter().any(|o| o == g))
            {
                topic.group = Some(id.to_owned());
                moved.push(topic.clone());
            }
        }
        for other in &others {
            self.persisted.groups.remove(other);
            self.persisted.group_names.remove(other);
        }
        self.save()?;
        let group = self.wire_group(id, chats);
        self.emit(json!({"type": "group", "group": group}));
        for topic in moved.iter().filter(|topic| !topic.deleted) {
            self.emit_topic(topic);
        }
        for other in others {
            self.emit(json!({"type": "group_removed", "id": other}));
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
            .filter(|(id, _)| !self.group_hidden(id))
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

    /// Whether all of group `id`'s chats are hidden, and it has some.
    fn group_hidden(&self, id: &str) -> bool {
        let topics = self.persisted.topics.values();
        let mut chats = topics
            .filter(|topic| !topic.deleted && topic.group.as_deref() == Some(id))
            .peekable();
        chats.peek().is_some() && chats.all(|topic| self.hidden(&topic.id))
    }

    /// The router's bound chats: references resolve to them, and every
    /// device gets the `topic` event of each chat whose muted or kept flag,
    /// or auto-delete time, changed.
    pub(crate) fn set_chats(&mut self, chats: Vec<BoundChat>) {
        self.hold_list();
        self.set_chats_held(chats);
        self.mark_elsewhere();
        self.release_list();
    }

    fn set_chats_held(&mut self, chats: Vec<BoundChat>) {
        let places_before = self.placements_shown();
        let members_before = self.member_chats();
        let group_chats_before = self.groups_now();
        self.chats.clear();
        // The router lists no group: their mute is the apps' own.
        let mut muted = self.muted_groups();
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
        let mut waiting_deletions = HashMap::new();
        let mut providers = HashMap::new();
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
        let mut link_keys = HashMap::new();
        let mut masters = HashSet::new();
        let mut locals = HashSet::new();
        let mut listed_managers = HashMap::new();
        let groups_before = self.wire_groups();
        self.connections.reported = true;
        for chat in chats {
            if let Some((worker, _)) = vendetta_protocol::worker_identity(&chat.conversation_key) {
                key_workers.insert(chat.topic.clone(), worker.to_owned());
            }
            self.chats
                .insert(chat.conversation_key.clone(), chat.topic.clone());
            let keys: Vec<String> = vendetta_protocol::reference::link_keys(
                &chat.conversation_key,
                chat.early_keys.iter().map(String::as_str),
                chat.process_key_spent,
            )
            .map(str::to_owned)
            .collect();
            // One links don't name says no hash, by which clients would open it.
            if keys.contains(&chat.conversation_key) {
                conversations.insert(
                    chat.topic.clone(),
                    vendetta_protocol::reference::conversation_hash(&chat.conversation_key),
                );
            }
            link_keys.insert(chat.topic.clone(), keys);
            conversation_keys.insert(chat.topic.clone(), chat.conversation_key.clone());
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
            if let Some(deletion) = chat.deletion {
                waiting_deletions.insert(chat.topic.clone(), deletion);
            }
            if let Some(stale) = chat.stale_build {
                stale_builds.insert(chat.topic.clone(), stale);
            }
            if let Some(provider) = chat.provider {
                providers.insert(chat.topic.clone(), provider);
            }
            match chat.picture.filter(|id| crate::app::is_picture(id)) {
                Some(picture) => {
                    pictures.insert(chat.topic.clone(), picture);
                }
                // Another worker's chat the listings lack, as while that worker
                // is unreachable: the picture it last had, which this worker holds.
                None if key_workers.contains_key(&chat.topic)
                    && !workers.contains_key(&chat.topic)
                    && !chat.local =>
                {
                    if let Some(kept) = self
                        .persisted
                        .topics
                        .get(&chat.topic)
                        .and_then(|meta| meta.picture.clone())
                    {
                        pictures.insert(chat.topic.clone(), kept);
                    }
                }
                None => {}
            }
            if let Some(why) = chat.ended {
                ended.insert(chat.topic.clone(), why);
            }
            if let Some(at) = chat.deletes_ms {
                deletes.insert(chat.topic, at);
            }
        }
        self.remember_masters(&mut masters);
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
        if self.masters != masters {
            self.masters = masters;
            self.put_away_changed();
        }
        self.locals = locals;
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
        // Kept, so the next start knows it before the router lists anything.
        let mut remembered = false;
        for topic in self.persisted.topics.values_mut() {
            let now = muted.contains(&topic.id);
            if topic.muted != now {
                topic.muted = now;
                remembered = true;
            }
        }
        if remembered && let Err(error) = self.save() {
            eprintln!("app: a muted chat was not saved: {error:#}");
        }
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
            self.waiting_deletions
                .keys()
                .chain(waiting_deletions.keys())
                .filter(|topic| self.waiting_deletions.get(*topic) != waiting_deletions.get(*topic))
                .cloned(),
        );
        self.waiting_deletions = waiting_deletions;
        changed.extend(
            self.providers
                .keys()
                .chain(providers.keys())
                .filter(|topic| self.providers.get(*topic) != providers.get(*topic))
                .cloned(),
        );
        self.providers = providers;
        changed.extend(
            self.pictures
                .keys()
                .chain(pictures.keys())
                .filter(|topic| self.pictures.get(*topic) != pictures.get(*topic))
                .cloned(),
        );
        self.pictures = pictures;
        self.remember_pictures();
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
        self.link_keys = link_keys;
        let rebound = self.conversation_keys != conversation_keys;
        if rebound {
            let before = std::mem::replace(&mut self.conversation_keys, conversation_keys);
            self.put_away_changed();
            for (topic, key) in before {
                let now = self.conversation_keys.get(&topic).cloned();
                if now.as_ref().is_some_and(|now| *now != key) {
                    self.left_conversation(&topic, &key);
                    // One that got its computer's name is the same one.
                    use vendetta_protocol::on_its_worker;
                    if now.is_some_and(|now| on_its_worker(&now) != on_its_worker(&key)) {
                        self.history_says(&topic, None);
                    }
                }
            }
        }
        self.remember_fleet_keys();
        self.remember_workers();
        self.sandboxes = sandboxes;
        self.declared = declared;
        self.shared = shared;
        self.shares = shares;
        // A manager's listing moves its members' places too.
        let places = self.placements_shown();
        changed.extend(
            places
                .iter()
                .filter(|(topic, place)| places_before.get(*topic) != Some(*place))
                .map(|(topic, _)| topic.clone()),
        );
        self.remember_places(&places);
        // A member's chat bound or gone changes what its manager's strip opens.
        // A member's own chat is bound or gone.
        let group_chats = self.groups_now().into_iter();
        let moved = group_chats.filter(|(topic, now)| group_chats_before.get(topic) != Some(now));
        changed.extend(moved.map(|(topic, _)| topic));
        let members = self.member_chats();
        changed.extend(
            members_before
                .keys()
                .chain(members.keys())
                .filter(|topic| members_before.get(*topic) != members.get(*topic))
                .cloned(),
        );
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
                self.line_moved(&topic);
            }
        }
        if rebound {
            self.sync_logs(|_| true);
        }
        self.sync_order();
        self.sync_pins();
    }

    /// Replaces the canonical conversation-key order from the worker; the
    /// list follows when the mapped topic-ID order changed.
    pub(crate) fn set_order(&mut self, keys: Vec<String>) {
        self.order_keys = keys;
        self.sync_order();
    }

    /// Maps the canonical conversation-key order to this endpoint's live/bound topic IDs.
    pub(crate) fn topic_order(&self) -> Vec<String> {
        self.topics_of(&self.order_keys)
    }

    /// Conversation keys as this endpoint's live or bound chats, in their
    /// order, once each; a key no chat has is left out.
    fn topics_of(&self, keys: &[String]) -> Vec<String> {
        let mut by_key: HashMap<&str, &str> = HashMap::with_capacity(self.conversation_keys.len());
        for (topic, key) in &self.conversation_keys {
            if self
                .persisted
                .topics
                .get(topic)
                .is_some_and(|meta| !meta.deleted)
            {
                by_key.insert(key.as_str(), topic.as_str());
            }
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for key in keys {
            if let Some(&topic) = by_key.get(key.as_str())
                && seen.insert(topic)
            {
                out.push(topic.to_owned());
            }
        }
        out
    }

    /// Replaces the owner's pins from the worker and emits a `pinned` event
    /// if what the apps see of them changed.
    pub(crate) fn set_owner_pins(&mut self, pins: vendetta_protocol::rpc::teams::Pins) {
        self.owner_pins = pins;
        self.sync_pins();
    }

    /// The owner's pins as the apps see them: agents as their chats.
    pub(crate) fn topic_pins(&self) -> wire::Pinned {
        wire::Pinned {
            agents: self.topics_of(&self.owner_pins.agents),
            projects: self.owner_pins.projects.clone(),
        }
    }

    fn sync_pins(&mut self) {
        let next = self.topic_pins();
        if next != self.shown_owner_pins {
            self.shown_owner_pins.clone_from(&next);
            self.emit(json!({"type": "pinned", "agents": next.agents, "projects": next.projects}));
        }
    }

    /// The manual order moves rows only through the list: devices get no
    /// order of their own.
    fn sync_order(&mut self) {
        let next = self.topic_order();
        if next != self.shown_order {
            self.shown_order = next;
            self.list_moved();
        }
    }

    /// The coordinator's worker a chat's agent runs on: the one its key or the
    /// listings name, else, for a bound chat this endpoint's worker lists as its
    /// own, that worker, else the one it last named. Every chat off a
    /// coordinator names none.
    pub(super) fn topic_worker(&self, topic: &str) -> Option<wire::TopicWorker> {
        self.listed_worker(topic).or_else(|| {
            self.in_fleet()
                .then(|| self.persisted.topics.get(topic)?.worker.clone())
                .flatten()
        })
    }

    /// Whether this endpoint is of a coordinator's fleet: a worker that joined
    /// one, or the coordinator's own app.
    fn in_fleet(&self) -> bool {
        self.worker_id.is_some() || !self.worker_ids.is_empty()
    }

    /// The worker the listings name for a chat, as [`Self::topic_worker`].
    pub(super) fn listed_worker(&self, topic: &str) -> Option<wire::TopicWorker> {
        if let Some(worker) = self.topic_workers.get(topic) {
            return Some(worker.clone());
        }
        // The worker its key names, though the listings lack its agent, once
        // that worker's name is known; its id is never shown as one.
        if let Some(id) = self.key_workers.get(topic) {
            return self.worker_name(id).map(|name| wire::TopicWorker {
                id: id.clone(),
                name: name.to_owned(),
            });
        }
        self.locals
            .contains(topic)
            .then(|| self.self_worker.clone())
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
    /// another worker of the fleet.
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
    pub(crate) fn worker_name(&self, id: &str) -> Option<&str> {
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
    ///
    /// On a worker's own app, a chat of another worker's agent: kept, and
    /// listed again by the coordinator's app or once its agent runs here.
    pub(crate) fn hidden(&self, topic: &str) -> bool {
        if self.group_chat_of(topic).is_some() {
            return !self.groups_shown();
        }
        if self.own_alone {
            return self.elsewhere.contains(topic);
        }
        !self.worker_ids.is_empty()
            && self
                .key_workers
                .get(topic)
                .is_some_and(|id| !self.worker_ids.contains(id))
    }

    /// Makes this a worker's own app. `bound` are the chats the router's saved
    /// state names, with their conversations: those of other workers' agents
    /// are hidden from the first snapshot, before the router reports any.
    pub(crate) fn show_own_alone(&mut self, bound: impl IntoIterator<Item = (String, String)>) {
        self.own_alone = true;
        self.elsewhere = bound
            .into_iter()
            .filter(|(_, key)| vendetta_protocol::worker_identity(key).is_some())
            .map(|(topic, _)| topic)
            .collect();
    }

    /// Marks the chats of other workers' agents, and has every device take
    /// the chats anew when one is hidden or shown again.
    fn mark_elsewhere(&mut self) {
        if !self.own_alone {
            return;
        }
        let mut marked = false;
        for topic in self.conversation_keys.keys() {
            marked |= match self.key_workers.contains_key(topic) {
                true => self.elsewhere.insert(topic.clone()),
                false => self.elsewhere.remove(topic),
            };
        }
        if marked {
            self.chats_anew();
        }
    }

    /// Which chats are hidden changed: every device takes them all again.
    pub(super) fn chats_anew(&mut self) {
        match super::new_epoch() {
            Ok(epoch) => self.epoch = epoch,
            Err(error) => eprintln!("app: the devices keep the chats they had: {error:#}"),
        }
        self.wakers.wake();
        self.list_moved();
    }

    /// Whether the conversation `key` is such a worker's.
    pub(super) fn key_hidden(&self, key: &str) -> bool {
        if self.own_alone {
            return vendetta_protocol::worker_identity(key).is_some();
        }
        !self.worker_ids.is_empty()
            && vendetta_protocol::worker_identity(key)
                .is_some_and(|(id, _)| !self.worker_ids.iter().any(|known| known == id))
    }

    /// The worker this app is served by, by its name.
    pub(crate) fn serving_worker(&self) -> Option<String> {
        let own = self.own_worker.as_ref().or(self.self_worker.as_ref());
        own.map(|worker| worker.name.clone())
    }

    /// On the coordinator's own app, the worker it is relayed through: its
    /// projects and sandboxes come with no worker's name. No chat goes by it.
    pub(crate) fn own_worker(&self) -> Option<&wire::TopicWorker> {
        self.own_worker.as_ref()
    }

    /// On the coordinator's own app, the worker it is relayed through, as just read.
    pub(crate) fn set_own_worker(&mut self, worker: Option<wire::TopicWorker>) {
        self.own_worker = worker;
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
        self.emit_locals();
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

    /// Who sent a prompt in the owner's place, with the sending agent's chat:
    /// the one its key names here, or another worker's by the key that worker
    /// has for it, never its session's copy in a sandbox or on the host.
    pub(super) fn wire_origin(&self, origin: &crate::PromptOrigin) -> wire::Origin {
        wire::Origin {
            kind: origin.kind,
            name: origin.name.as_ref().map(|name| match origin.kind {
                wire::OriginKind::Agent => wire::clean_title(name, None),
                _ => name.clone(),
            }),
            topic: origin.conversation_key.as_ref().and_then(|key| {
                self.chats
                    .get(key)
                    .or_else(|| self.other_workers_chat(key))
                    .cloned()
            }),
            via: origin.via.clone(),
        }
    }

    /// The chat of the agent another worker lists as `key`.
    fn other_workers_chat(&self, key: &str) -> Option<&String> {
        let named = self
            .links
            .get(&vendetta_protocol::reference::key_hash(key))?;
        let theirs = named.iter().filter_map(|topic| {
            let held = self.conversation_keys.get(topic)?;
            let (_, inner) = vendetta_protocol::worker_identity(held)?;
            (inner == key).then_some((topic, held.as_str()))
        });
        self.opened(theirs, None)
    }

    /// Points each reference at the app chat of its conversation.
    pub(super) fn link_refs(&self, message: &mut wire::Message) {
        let from = message.topic.as_deref();
        for reference in &mut message.refs {
            self.link_ref(reference, from);
        }
        if let Some(progress) = &mut message.progress {
            self.link_progress(progress, from);
        }
        if let Some(update) = &mut message.progress_update {
            for change in &mut update.changes {
                if let Some(link) = &mut change.item.link {
                    self.link_ref(link, from);
                }
            }
        }
        if message.from == wire::Sender::Owner && self.worker_read && self.own_id().is_none() {
            self.link_mentions(message);
        }
    }

    /// Points the mentions sent while this worker was joined to a coordinator
    /// at their agents' chats now that it left: their links have its id then,
    /// their keys not.
    fn link_mentions(&self, message: &mut wire::Message) {
        if message
            .refs
            .iter()
            .all(|reference| reference.topic.is_some())
        {
            return;
        }
        let (_, mentions) = vendetta_kit::mentions::shown(&message.text).unwrap_or_default();
        for mention in mentions {
            let topic = self
                .chats
                .get(&mention.id)
                .filter(|t| self.topic(t).is_some());
            for reference in &mut message.refs {
                if reference.topic.is_none() && reference.link == mention.link {
                    reference.topic = topic.cloned();
                }
            }
        }
    }

    /// Points a reference written in chat `from` at the chat it opens.
    fn link_ref(&self, reference: &mut wire::Ref, from: Option<&str>) {
        reference.topic = vendetta_protocol::reference::parse(&reference.link)
            .and_then(|parsed| self.linked_chat(&parsed.hash, from))
            .cloned();
    }

    /// Points each item's link in chat `from`'s plan at the app chat of its
    /// conversation.
    pub(super) fn link_progress(&self, progress: &mut wire::Progress, from: Option<&str>) {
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
                self.link_ref(link, from);
            }
        }
    }

    /// Sets every chat's place in a team, and tells devices about each chat
    /// whose place changed.
    /// Each bound chat's state as the worker lists its agent now, by
    /// conversation key: chats whose shown state changes go to devices at
    /// once, ahead of the router's saved rename.
    pub(crate) fn set_live_states(&mut self, states: &HashMap<String, Live>) {
        self.hold_list();
        self.set_live_states_held(states);
        self.release_list();
    }

    /// Shows chat `id` exited at once, as a Stop's confirmed exit of
    /// `process` reaches the listing and the router's name only later. Not one
    /// whose conversation another process already runs.
    pub(crate) fn mark_stopped(&mut self, id: &str, process: &str) {
        let Some(topic) = self.persisted.topics.get(id).cloned() else {
            return;
        };
        let resumed = self
            .conversation_keys
            .get(id)
            .and_then(|key| self.processes.get(key))
            .is_some_and(|listed| listed != process);
        if topic.deleted || resumed {
            return;
        }
        self.hold_list();
        self.stopped.insert(id.to_owned(), process.to_owned());
        self.emit_topic(&topic);
        self.release_list();
    }

    /// The conversation of the chat `topic`, and the process that runs it, as last listed.
    pub(crate) fn runs(&self, topic: &str) -> Option<(String, Option<String>)> {
        let key = self.conversation_keys.get(topic)?;
        Some((key.clone(), self.processes.get(key).cloned()))
    }

    /// Takes each listed conversation's process: a stopped chat another
    /// process runs is stopped no more.
    pub(crate) fn set_processes(&mut self, processes: HashMap<String, String>) {
        self.processes = processes;
        let resumed: Vec<String> = self
            .stopped
            .iter()
            .filter(|(topic, process)| {
                self.conversation_keys
                    .get(*topic)
                    .and_then(|key| self.processes.get(key))
                    .is_some_and(|listed| listed != *process)
            })
            .map(|(topic, _)| topic.clone())
            .collect();
        if resumed.is_empty() {
            return;
        }
        self.hold_list();
        for id in resumed {
            self.stopped.remove(&id);
            if let Some(topic) = self.persisted.topics.get(&id).cloned()
                && !topic.deleted
            {
                self.emit_topic(&topic);
            }
        }
        self.release_list();
    }

    fn set_live_states_held(&mut self, states: &HashMap<String, Live>) {
        let live: HashMap<String, Live> = self
            .conversation_keys
            .iter()
            .filter_map(|(topic, key)| Some((topic.clone(), states.get(key)?.clone())))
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
            (
                topic.state,
                topic.turn_started_ms,
                topic.permission_mode,
                topic.headless,
                topic.choice_ms,
                topic.compacting_ms,
                topic.running_jobs,
                topic.team_member,
            )
        };
        let before: Vec<_> = changed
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

    /// Records which live listed conversations run headless, including agents
    /// whose state is Unknown (which `set_live_states` leaves to the router).
    pub(crate) fn set_live_headless(&mut self, keys: &HashSet<String>) {
        self.hold_list();
        let next: HashSet<String> = self
            .conversation_keys
            .iter()
            .filter(|(_, key)| keys.contains(*key))
            .map(|(topic, _)| topic.clone())
            .collect();
        let mut changed: Vec<String> = self
            .live_headless
            .symmetric_difference(&next)
            .cloned()
            .collect();
        changed.sort();
        let before: Vec<Option<bool>> = changed
            .iter()
            .map(|id| {
                self.persisted
                    .topics
                    .get(id)
                    .map(|topic| self.wire_topic(topic).headless)
            })
            .collect();
        self.live_headless = next;
        for (id, before) in changed.iter().zip(before) {
            if let Some(topic) = self.persisted.topics.get(id).cloned()
                && !topic.deleted
                && Some(self.wire_topic(&topic).headless) != before
            {
                self.emit_topic(&topic);
            }
        }
        self.release_list();
    }

    pub(crate) fn set_teams(&mut self, teams: HashMap<String, Placement>) {
        self.hold_list();
        self.set_teams_held(teams);
        self.release_list();
    }

    fn set_teams_held(&mut self, teams: HashMap<String, Placement>) {
        let before = self.placements_shown();
        self.teams = teams;
        self.teams_read = true;
        self.places_moved(&before);
    }

    /// Saves each chat's place and tells devices of those that differ from
    /// `before`.
    pub(super) fn places_moved(&mut self, before: &HashMap<String, Placement>) {
        let places = self.placements_shown();
        let mut changed: Vec<&String> = places
            .iter()
            .filter(|(topic, place)| before.get(*topic) != Some(*place))
            .map(|(topic, _)| topic)
            .collect();
        changed.sort();
        self.remember_places(&places);
        for id in changed {
            if let Some(topic) = self.persisted.topics.get(id).cloned() {
                self.emit_topic(&topic);
            }
        }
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
    pub(crate) fn received_group(
        &mut self,
        project: &str,
        from: wire::SharedFrom,
    ) -> Result<String> {
        let changed = self.received.insert(project.to_owned(), from.clone()) != Some(from);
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
                .and_then(|group| state.group_title(group));
            (state.wire_topic(meta).title, project)
        }
        None => ("Vendetta".into(), None),
    }
}
