//! The router's chats on the app: project groups, creating, renaming, and
//! deleting topics, and the bindings it lists.
use super::*;

impl App {
    pub(super) fn create_group(&mut self, project: &str, name: &str) -> Result<String> {
        let mut state = self.hub.lock();
        // A project has one group: the app may have made it already, as for a
        // project shared with this person before any of its agents ran.
        if let Some(id) = state.group_of(project) {
            state.name_group(&id, name)?;
            drop(state);
            self.hub.changed.notify_all();
            return Ok(id);
        }
        let id = format!("g{}", state.next_id());
        state.persisted.groups.insert(id.clone(), project.into());
        state.set_group_name(&id, project, name);
        state.save()?;
        let group = state.wire_group(&id, project);
        state.emit(json!({"type": "group", "group": group}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }

    /// A group renamed for its project's record; with `first`, the router
    /// keeps it as Chats, and so does the app, whatever key it had.
    pub(super) fn arrange_group(
        &mut self,
        group: &str,
        name: &str,
        rename: bool,
        first: bool,
    ) -> Result<()> {
        if !rename && !first {
            return Ok(());
        }
        let mut state = self.hub.lock();
        ensure!(
            state.persisted.groups.contains_key(group),
            "Unknown app project group"
        );
        if first {
            state.become_chats(group)?;
        } else {
            state.name_group(group, name)?;
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// Chats of group `from` moved into `into`, `threads` or every one; with
    /// every one, `from` goes, and devices drop it on `group_removed`.
    pub(super) fn move_chats(
        &mut self,
        from: &str,
        into: &str,
        threads: Option<&[String]>,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        ensure!(
            state.persisted.groups.contains_key(into),
            "Unknown app project group"
        );
        let moved: Vec<TopicMeta> = state
            .persisted
            .topics
            .values_mut()
            .filter(|topic| {
                topic.group.as_deref() == Some(from)
                    && threads.is_none_or(|threads| threads.contains(&topic.id))
            })
            .map(|topic| {
                topic.group = Some(into.to_owned());
                topic.clone()
            })
            .collect();
        let removed = threads.is_none() && state.persisted.groups.remove(from).is_some();
        if removed {
            state.persisted.group_names.remove(from);
        }
        if moved.is_empty() && !removed {
            return Ok(());
        }
        state.save()?;
        for topic in moved.iter().filter(|topic| !topic.deleted) {
            state.emit_topic(topic);
        }
        if removed {
            state.emit(json!({"type": "group_removed", "id": from}));
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    pub(super) fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        self.open_topic(name, group, None)
    }

    /// A new chat; `agent`'s, when the router opens it for one, shows under
    /// its listed managers, muted as listed, from its first `topic` event.
    pub(super) fn open_topic(
        &mut self,
        name: &str,
        group: Option<&str>,
        agent: Option<&crate::router::Agent>,
    ) -> Result<Destination> {
        let mut state = self.hub.lock();
        ensure!(
            state.persisted.topics.len() < MAX_TOPICS,
            "App topic limit reached"
        );
        if let Some(group) = group {
            ensure!(
                state.persisted.groups.contains_key(group),
                "Unknown app project group"
            );
        }
        let id = format!("t{}", state.next_id());
        let topic = TopicMeta {
            id: id.clone(),
            name: name.into(),
            group: group.map(str::to_owned),
            // Its conversation's creation, as the worker lists it, so every
            // surface orders it alike; else now.
            created_ms: agent
                .and_then(|agent| agent.created_ms)
                .unwrap_or_else(crate::app_devices::now_ms),
            deleted: false,
            read: 0,
            avatar: None,
            pins: Vec::new(),
            start: None,
            launch: None,
            fleet_key: None,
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
        };
        state.persisted.topics.insert(id.clone(), topic.clone());
        state.save()?;
        if let Some(agent) = agent {
            state.listed_for(&id, agent);
        }
        state.emit_topic(&topic);
        drop(state);
        self.hub.changed.notify_all();
        Ok(Destination {
            channel: CHANNEL.into(),
            thread: Some(id),
            group: group.map(str::to_owned),
        })
    }

    pub(super) fn rename(
        &mut self,
        destination: &Destination,
        name: &str,
    ) -> Result<RenameOutcome> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?.context("The root chat has no name")?;
        let previous = state.persisted.topics.get(&topic).cloned();
        let meta = state.persisted.topics.get_mut(&topic).expect("checked");
        meta.name = name.into();
        let meta = meta.clone();
        if let Err(error) = state.save() {
            // Nothing was published; restore the in-memory name.
            if let Some(previous) = previous {
                state.persisted.topics.insert(topic, previous);
            }
            return Err(error);
        }
        let previous_state = previous.map(|previous| parse_name(&previous.name).0);
        let (current, _) = parse_name(name);
        // A chat no longer running has nothing in flight, so its next turn starts empty.
        if current != TopicState::Running {
            state.tools.remove(&topic);
        }
        // An exited agent's subagents ended with it.
        if current == TopicState::Exited {
            state.subagents.remove(&topic);
        }
        state.emit_topic(&meta);
        state.observe_state(&topic, current);
        if current == TopicState::Approval && previous_state != Some(TopicState::Approval) {
            let notice = wire::Message::new(
                String::new(),
                Some(topic.clone()),
                Sender::Agent,
                crate::app_devices::now_ms(),
                Kind::Text,
                "Approval required. Review it in the provider terminal; the app cannot approve."
                    .into(),
            );
            notify(&mut state, &notice);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(RenameOutcome::Applied)
    }

    pub(super) fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool> {
        let state = self.hub.lock();
        let topic = Self::check(&state, destination)?.context("The root chat has no name")?;
        Ok(state.topic(&topic).is_some_and(|topic| topic.name == name))
    }

    /// The chat's newest message, by its ID, which is its time: one the owner
    /// read or has yet to, or one sent since this process started. What
    /// history showed again says nothing of the chat.
    pub(super) fn chat_activity(&self, destination: &Destination) -> Option<u64> {
        let state = self.hub.lock();
        let topic = Self::check(&state, destination).ok()??;
        let meta = state.topic(&topic)?;
        let shown = state
            .messages
            .get(&Some(topic.clone()))
            .into_iter()
            .flatten();
        shown
            .filter(|message| !message.history)
            .filter_map(|message| message.id.parse().ok())
            .chain(meta.unread.iter().copied())
            .chain((meta.read > 0).then_some(meta.read))
            .max()
    }

    pub(super) fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let mut state = self.hub.lock();
        let topic =
            Self::check(&state, destination)?.context("Refusing to delete the root chat")?;
        // A new agent's chat still starting, failed ones too, is the start's:
        // its conversation goes, and the chat stays unbound for Retry.
        if state.start_of(&topic).is_some() {
            return Ok(());
        }
        let meta = state.persisted.topics.get_mut(&topic).expect("checked");
        meta.deleted = true;
        let avatar = meta.avatar.take();
        meta.pins.clear();
        state
            .persisted
            .page_chats
            .retain(|chat| chat.topic.as_deref() != Some(topic.as_str()));
        state.save()?;
        state.forget_avatar(avatar.as_ref());
        state.messages.remove(&Some(topic.clone()));
        state
            .followed
            .retain(|held| held.topic.as_ref() != Some(&topic));
        state.tools.remove(&topic);
        state.subagents.remove(&topic);
        state.shown_pins.remove(&topic);
        state.emit(json!({"type": "topic_deleted", "topic": topic}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    pub(super) fn set_chats(&mut self, chats: &[crate::Chat]) {
        let mut state = self.hub.lock();
        let chats = chats
            .iter()
            .filter_map(|chat| {
                let topic = Self::check(&state, &chat.destination).ok()??;
                Some(BoundChat {
                    topic,
                    conversation_key: chat.conversation_key.clone(),
                    early_keys: chat.early_keys.clone(),
                    process_key_spent: chat.process_key_spent,
                    muted: chat.muted,
                    kept: chat.kept,
                    ephemeral: chat.ephemeral,
                    deletes_ms: chat.deletes_ms,
                    picture: chat.picture.clone(),
                    sandbox: chat.sandbox.clone(),
                    worker: chat.worker.clone(),
                    local: chat.local,
                    checkout: chat.checkout.clone(),
                    declared: chat.declared.clone(),
                    shared: chat.shared.clone(),
                    shares: chat.shares.clone(),
                    reload_pending: chat.reload_pending,
                    stale_ms: chat.stale_ms,
                    limit_resets_ms: chat.limit_resets_ms,
                    background: chat.background,
                    turn_started_ms: chat.turn_started_ms,
                    stopping_ms: chat.stopping_ms,
                    stale_build: chat.stale_build.clone(),
                    master: chat.master,
                    managers: chat.managers.clone(),
                    ended: chat.ended.clone(),
                    provider: (!chat.provider.is_empty()).then(|| chat.provider.clone()),
                })
            })
            .collect::<Vec<BoundChat>>();
        state.launches_bound(&chats);
        state.set_chats(chats);
        drop(state);
        self.hub.changed.notify_all();
    }
}
