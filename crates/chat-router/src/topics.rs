//! Topics: adopting live agents, renaming and archiving their topics, and showing a conversation's history and prompts.

use super::{notices::Ask, running::Drained, *};

/// How soon a conversation a process left is asked about again, a chat that
/// would not delete is tried again.
const SAVED_RECHECK: Duration = Duration::from_secs(60);

/// How long an exit the history does not record is asked after, before its
/// chat is left to the rotation.
const LEFT_WAIT: Duration = Duration::from_secs(15);

impl Router {
    /// Notes which conversations are gone from the listing since the last one.
    pub(super) fn note_left(&mut self, agents: &[Agent]) {
        let listed: HashSet<String> = agents
            .iter()
            .map(|agent| agent.conversation_key.clone())
            .collect();
        for key in self.listed.difference(&listed) {
            self.left.insert(key.clone(), (Instant::now(), None));
        }
        self.left
            .retain(|key, (since, _)| !listed.contains(key) && since.elapsed() < LEFT_WAIT);
        self.listed = listed;
    }

    /// Chats in `order`, leaving out `fresh`, whose agent left the listing and
    /// whose exit the history records: each shows at once, once. One the history
    /// does not have as exited yet, as while its worker is out of reach, is
    /// asked about again for a while, then waits for its turn in the rotation.
    pub(super) fn exited_topics(&mut self, order: &[usize], fresh: &[usize]) -> Vec<usize> {
        let mut exited = Vec::new();
        let mut asked = 0;
        for &index in order {
            if asked == TOPICS_PER_TICK {
                break;
            }
            let topic = &self.state.topics[index];
            if fresh.contains(&index) || topic.closed || topic.pending.is_some() {
                continue;
            }
            let key = topic.conversation_key.clone();
            let Some(&(since, last)) = self.left.get(&key) else {
                continue;
            };
            if last.is_some_and(|at| at.elapsed() < self.left_retry) {
                continue;
            }
            asked += 1;
            if matches!(self.exit_entry(&key), Ok(Some(_))) && !self.restarting(index) {
                self.left.remove(&key);
                self.unheard.remove(&key);
                exited.push(index);
            } else {
                self.left.insert(key, (since, Some(Instant::now())));
            }
        }
        exited
    }

    /// Chats whose name changed since they were last synced, as by a rename,
    /// in `order`, leaving out `fresh`: a live chat whose agent's title
    /// changed, or an exited one whose owner name did. Each comes once per
    /// change, whatever the platform makes of the name; never one whose last
    /// rename is still uncertain or deferred.
    pub(super) fn renamed_topics(
        &mut self,
        agents: &[Agent],
        order: &[usize],
        fresh: &[usize],
    ) -> Vec<usize> {
        let names = self.owner_names().unwrap_or_default();
        order
            .iter()
            .copied()
            .filter(|index| !fresh.contains(index))
            .filter(|&index| {
                let topic = &self.state.topics[index];
                if topic.rename.is_some() || topic.rename_after_ms.is_some() {
                    return false;
                }
                let key = &topic.conversation_key;
                let mut live = agents
                    .iter()
                    .filter(|agent| &agent.conversation_key == key)
                    .peekable();
                if live.peek().is_none() {
                    // As reconcile archives it: no agent under its process either.
                    return !agents
                        .iter()
                        .any(|agent| agent.process_key == topic.process_key)
                        && names.get(key) != self.archived_names.get(key);
                }
                live.any(|agent| {
                    self.synced_titles
                        .get(key)
                        .is_some_and(|last| *last != agent.title)
                })
            })
            .take(TOPICS_PER_TICK)
            .collect()
    }

    /// Chats whose agent's listed state differs from what the chat last
    /// showed, or that another process now runs, as after a restart, or that list a question the chat has not shown, and chats
    /// whose open question another step saw first. A question the bridge
    /// shows before the listing does keeps its chat out. An unknown state passes on its own grace, and a
    /// chat waiting on a fence syncs once it settles.
    pub(super) fn changed_topics(
        &self,
        agents: &[Agent],
        order: &[usize],
        fresh: &[usize],
    ) -> Vec<usize> {
        order
            .iter()
            .copied()
            .filter(|index| !fresh.contains(index))
            .filter(|&index| {
                let topic = &self.state.topics[index];
                topic.pending.is_none()
                    && (self.unannounced.contains(&topic.conversation_key)
                        || agents.iter().any(|agent| {
                            agent.conversation_key == topic.conversation_key
                                && (topic.process_key != agent.process_key
                                    || (agent.question_pending && !topic.question_pending)
                                    || (agent.state != AgentState::Unknown
                                        && topic.state != Some(agent.state))
                                    // An approval the owner answered shows its end at once.
                                    || (topic.state == Some(AgentState::Approval)
                                        && agent.state != AgentState::Approval
                                        && self.answered_approvals.contains(&agent.process_key)))
                        }))
            })
            .take(TOPICS_PER_TICK)
            .collect()
    }

    /// The group of `agent`'s project, keyed by its record
    /// ([`crate::project_key`]), made when it has none; `arrange_places`
    /// renames it after its record.
    pub(super) fn project_group(&mut self, agent: &Agent) -> Result<Option<String>> {
        if !self.transport.capabilities().groups_projects {
            return Ok(None);
        }
        let project = crate::project_key(agent);
        // Chats is one group, named Chats, whatever session a chat runs in.
        let title = crate::project_title(agent);
        let name = if project == title || project == vendetta_protocol::CHATS {
            ""
        } else {
            title
        };
        ensure!(
            bounded(project, 8192) && name.len() <= 8192,
            "Invalid agent project identity"
        );
        let mut groups = self.state.projects.iter();
        let index = match groups.position(|group| group.project == project) {
            Some(index) => {
                let id = self.state.projects[index].id.clone();
                ensure!(
                    id.is_some() || self.transport.capabilities().opens_chats,
                    "Project category creation outcome is uncertain; it will not be replayed"
                );
                if id.is_some() {
                    return Ok(id);
                }
                index
            }
            None => {
                ensure!(
                    self.state.projects.len() < MAX_PROJECTS,
                    "Messaging project limit reached"
                );
                self.state.projects.push(ProjectGroup {
                    project: project.into(),
                    name: name.into(),
                    id: None,
                    named: true,
                });
                self.save()?;
                self.state.projects.len() - 1
            }
        };
        let shown = crate::project_label(self.state.projects[index].shown()).into_owned();
        self.active()?;
        let id = self.effect()?.create_group(project, &shown).map_err(|_| {
            anyhow::anyhow!(
                "Project category creation outcome is uncertain; it will not be replayed"
            )
        })?;
        ensure!(
            bounded(&id, 256)
                && !self
                    .state
                    .projects
                    .iter()
                    .any(|group| group.id.as_ref() == Some(&id)),
            "Invalid or duplicate project category receipt; creation will not be replayed"
        );
        self.state.projects[index].id = Some(id.clone());
        self.save()?;
        Ok(Some(id))
    }

    /// Puts the project groups and the Master's conversation in place, a few
    /// a tick: each group named for its project (once) and Chats first; the
    /// Master's conversation first in Chats. A failure is left for the next run.
    pub(super) fn arrange_places(&mut self, agents: &[Agent]) -> Result<()> {
        if !self.transport.capabilities().groups_projects {
            return Ok(());
        }
        // A record renamed: its group is named again, as its agents now report its record's name.
        let mut renamed = false;
        // Chats keeps its own name; one a chat's session gave it goes.
        if let Some(group) = self
            .state
            .projects
            .iter_mut()
            .find(|group| group.project == vendetta_protocol::CHATS && !group.name.is_empty())
        {
            group.name.clear();
            group.named = false;
            if let Some(id) = &group.id {
                self.arranged.remove(id);
            }
            renamed = true;
        }
        for agent in agents {
            let project = crate::project_key(agent);
            let title = crate::project_title(agent);
            if project == title
                || project == vendetta_protocol::CHATS
                || title.is_empty()
                || title.len() > 8192
            {
                continue;
            }
            if let Some(group) = self
                .state
                .projects
                .iter_mut()
                .find(|group| group.project == project && group.name != title)
            {
                group.name = title.to_owned();
                group.named = false;
                if let Some(id) = &group.id {
                    self.arranged.remove(id);
                }
                renamed = true;
            }
        }
        if renamed {
            self.save()?;
        }
        let mut budget = TOPICS_PER_TICK;
        // Ended chats follow their project's name: no live agent retitles them.
        let titles: std::collections::HashMap<String, String> = self
            .state
            .projects
            .iter()
            .filter_map(|group| {
                Some((
                    group.id.clone()?,
                    crate::project_label(group.shown()).into_owned(),
                ))
            })
            .collect();
        let retitles: Vec<(usize, String)> = self
            .state
            .topics
            .iter()
            .enumerate()
            .filter(|(_, topic)| {
                !topic.deleted
                    && !topic.superseded
                    && topic.pending.is_none()
                    && !agents
                        .iter()
                        .any(|agent| agent.conversation_key == topic.conversation_key)
            })
            .filter_map(|(index, topic)| {
                let group = topic.destination.as_ref()?.group.as_ref()?;
                Some((index, retitled_topic_name(&topic.name, titles.get(group)?)?))
            })
            .take(budget)
            .collect();
        for (index, name) in retitles {
            budget -= 1;
            // A failed rename is tried again on a later tick.
            let _ = self.rename_topic(index, name);
        }
        for index in 0..self.state.projects.len() {
            let group = &self.state.projects[index];
            let Some(id) = group.id.clone() else {
                continue;
            };
            if budget == 0 {
                return Ok(());
            }
            if !self.arranged.insert(id.clone()) {
                continue;
            }
            budget -= 1;
            let name = crate::project_label(group.shown()).into_owned();
            let (first, rename) = (group.project == vendetta_protocol::CHATS, !group.named);
            self.active()?;
            if self
                .effect()?
                .arrange_group(&id, &name, rename, first)
                .is_ok()
                && rename
            {
                self.state.projects[index].named = true;
                self.save()?;
            }
        }
        let master = self
            .master(agents)
            .map(|agent| agent.conversation_key.clone());
        let place = self
            .state
            .topics
            .iter()
            .filter(|topic| {
                master.as_ref() == Some(&topic.conversation_key)
                    && !topic.deleted
                    && !topic.superseded
                    && topic.pending.is_none()
            })
            .find_map(|topic| topic.destination.clone())
            .filter(|destination| destination.group.is_some());
        if let Some(destination) = place
            && let Some(thread) = destination.thread.clone()
            && budget > 0
            && self.arranged.insert(thread)
        {
            self.active()?;
            let _ = self.effect()?.place_first(&destination);
        }
        Ok(())
    }

    /// Whether `topic`'s chat was never confirmed made, on a platform that
    /// finds the one it made: it is made good once its agent is adopted again.
    pub(super) fn remakes(&self, topic: &Topic) -> bool {
        self.transport.capabilities().opens_chats
            && (matches!(topic.pending, Some(Pending::Create))
                || recovery::quarantined_create(topic))
    }

    /// The topic of `agent` that [`Self::remakes`] its chat, unless another
    /// has its conversation.
    fn unmade(&self, agent: &Agent) -> Option<usize> {
        let topics = &self.state.topics;
        let index = topics
            .iter()
            .position(|topic| topic.conversation_key == agent.conversation_key)
            .or_else(|| {
                topics.iter().position(|topic| {
                    self.remakes(topic) && agent.was_listed_as(&topic.conversation_key)
                })
            })?;
        self.remakes(&topics[index]).then_some(index)
    }

    pub(crate) fn adopt(&mut self, agent: &Agent, master: bool) -> Result<()> {
        let unmade = self.unmade(agent);
        if !self.transport.capabilities().opens_chats
            && self.state.topics.iter().any(|topic| {
                recovery::quarantined_create(topic)
                    && (topic.conversation_key == agent.conversation_key
                        || (!topic.session_known && topic.process_key == agent.process_key))
            })
        {
            return Ok(());
        }
        if self.pending_session_launch(agent) {
            return Ok(());
        }
        if self.state.topics.iter().any(|topic| {
            matches!(&topic.pending, Some(Pending::ConversationReset { master, session, window, pane, .. })
                if (*master && self.is_master(agent))
                    || agent.process_key == topic.process_key
                    || (agent.sandbox.is_none() && !agent.pane.is_empty()
                        && agent.tmux_session_id == *session && agent.window == *window && agent.pane == *pane
                        && process_of(&topic.process_key)
                            .zip(process_of(&agent.process_key))
                            .is_some_and(|(old, current)| old.0 == current.0)))
        }) {
            // A reset with a lost, replaced or ambiguous identity cannot mint a
            // second topic or resurrect the old conversation.
            return Ok(());
        }
        if self.state.topics.iter().any(|topic| {
            topic.deleted
                && topic.conversation_key != agent.conversation_key
                && !topic.session_known
                && !topic.superseded
                && topic.process_key == agent.process_key
        }) {
            return Ok(());
        }
        // A conversation whose topic was deleted gets a new one only once it is
        // resumed: its deleted process exited and another, live process of the
        // same provider holds it. The deleted topic itself is never recreated.
        // A retired topic is not the conversation's.
        let revived = self.state.topics.iter().position(|topic| {
            topic.deleted && !topic.superseded && topic.conversation_key == agent.conversation_key
        });
        if let Some(index) = revived {
            let topic = &self.state.topics[index];
            if !topic.session_known
                || agent.session_id.is_empty()
                || topic.pending.is_some()
                || topic.provider != agent.provider
                || topic.process_key == agent.process_key
                || self.state.topics.iter().enumerate().any(|(other, topic)| {
                    other != index
                        && (topic.conversation_key == agent.conversation_key
                            || (!topic.session_known && topic.process_key == agent.process_key))
                })
                || !self
                    .control
                    .process_replaced(&topic.process_key, &agent.process_key)
            {
                return Ok(());
            }
        }
        // The new topic takes the place of one whose chat was never confirmed.
        let revived = revived.or(unmade);
        if revived.is_none() && self.follow_moved(&agent.conversation_key, &agent.early_keys)? {
            // What it said since it came is not in the chat yet.
            let cursor = self
                .has(agent.provider.as_str(), Capability::PluginTranscripts)
                .then(|| self.cursor_since_start(agent))
                .transpose()?;
            let mut topics = self.state.topics.iter_mut();
            if let Some(topic) =
                topics.find(|topic| topic.conversation_key == agent.conversation_key)
            {
                topic.hold(agent);
                topic.cursor = cursor;
            }
            self.save()?;
            return Ok(());
        }
        let exact = revived
            .is_none()
            .then(|| {
                self.state.topics.iter().position(|topic| {
                    !topic.superseded && topic.conversation_key == agent.conversation_key
                })
            })
            .flatten();
        // A conversation its live process left with nothing saved in it, as by
        // Claude's /resume right after a start: its chat goes on as this one's,
        // or goes when this one has its own.
        if !agent.session_id.is_empty()
            && let Some(left) = self.left_unsaved(agent)
        {
            if exact.is_none() && revived.is_none() {
                self.carry_over(left, &agent.conversation_key);
                self.state.topics[left].hold(agent);
                self.state.topics[left].start_over();
                self.state.drop_retired();
                self.save()?;
                return Ok(());
            }
            self.drop_chat(left)?;
            return self.adopt(agent, master);
        }
        let provisional = (!agent.session_id.is_empty())
            .then(|| {
                self.state.topics.iter().position(|topic| {
                    !topic.session_known
                        && !topic.superseded
                        && topic.process_key == agent.process_key
                        && topic.conversation_key != agent.conversation_key
                })
            })
            .flatten()
            .filter(|index| unmade != Some(*index));
        if let Some(index) = provisional {
            ensure!(
                self.state.topics[index].pending.is_none(),
                "Provisional agent identity has an uncertain operation"
            );
            if exact.is_some() {
                if self.archive(index)? {
                    self.state.topics[index].superseded = true;
                    self.save()?;
                }
            } else {
                // Its first message may have been answered by now.
                let cursor = if self.has(agent.provider.as_str(), Capability::PluginTranscripts) {
                    Some(self.cursor_since_start(agent)?)
                } else {
                    None
                };
                let old_key = self.state.topics[index].conversation_key.clone();
                self.handles.remove(&old_key);
                self.synced_titles.remove(&old_key);
                self.archived_names.remove(&old_key);
                self.live_text.remove(&old_key);
                let topic = &mut self.state.topics[index];
                topic.hold(agent);
                topic.session_known = true;
                topic.start_over();
                topic.cursor = cursor;
                self.save()?;
                return Ok(());
            }
        }
        if let Some(index) = exact {
            ensure!(
                self.state.topics[index].provider == agent.provider,
                "Conversation provider changed; routing is blocked"
            );
            let topic = &mut self.state.topics[index];
            if let Some(Pending::Input { sequence }) = topic.pending
                && topic.session_known
                && !agent.session_id.is_empty()
                && !topic.superseded
                && !topic.closing
                && self.state.offset.is_some_and(|offset| sequence < offset)
                && self
                    .control
                    .process_replaced(&topic.process_key, &agent.process_key)
            {
                // The old request stays consumed and its outcome stays unknown.
                // Only future owner input may reach the exact resumed conversation.
                // Keep the latest retired receipt; offset/history retain all older
                // no-replay watermarks without an unbounded operation journal.
                topic.retired_input = Some(RetiredInput {
                    process_key: topic.process_key.clone(),
                    sequence,
                });
                topic.pending = None;
                self.save()?;
            }
            if let Some(Pending::Resume {
                sequence,
                previous_process,
            }) = &self.state.topics[index].pending
                && self.state.topics[index].session_known
                && !agent.session_id.is_empty()
                && !self.state.topics[index].superseded
                && (!self.state.topics[index].closing || self.state.topics[index].closed)
                && self.state.offset.is_some_and(|offset| *sequence < offset)
                && !self.held_prompts.contains_key(&agent.conversation_key)
                && !agent.question_pending
                && matches!(
                    agent.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
                && self
                    .control
                    .process_replaced(previous_process, &agent.process_key)
            {
                // Observing the exact live replacement settles only the launch.
                // The consumed owner prompt is never resubmitted.
                self.state.topics[index].pending = None;
                self.save()?;
            }
            return Ok(());
        }
        // Transcript-backed providers need a conversation identity before a topic
        // is useful. Startup/helper processes may never acquire one; a process
        // title alone must not create an orphan beside the real conversation.
        // Where a plugin tells of them, a chat's first message starts one.
        if self.has(agent.provider.as_str(), Capability::Transcripts)
            && !self.has(agent.provider.as_str(), Capability::PluginTranscripts)
            && agent.session_id.is_empty()
        {
            return Ok(());
        }
        ensure!(
            revived.is_some() || self.state.topics.len() < MAX_TOPICS,
            "Messaging topic limit reached"
        );
        let cursor = if self
            .state
            .session_launches
            .iter()
            .any(|launch| launch.completed.as_deref() == Some(agent.conversation_key.as_str()))
        {
            if !matches!(agent.state, AgentState::Idle | AgentState::Input)
                || agent.question_pending
            {
                return Ok(());
            }
            // A new session has its identity before its first transcript.
            // Reserve the existing guarded baseline, without submitting a prompt.
            let baseline = self.call("prepare_agent_messages", json!({"id": agent.id}))?;
            ensure!(
                baseline["id"] == agent.id,
                "New session baseline identity changed"
            );
            Some(
                baseline["cursor"]
                    .as_str()
                    .filter(|cursor| bounded(cursor, 8192))
                    .context("Invalid new session reply baseline")?
                    .to_owned(),
            )
        } else {
            None
        };
        let mut adopted = false;
        let original_destination = match self.session_destination(agent) {
            Some(destination) => Some(destination),
            None => match self.effect()?.opened_for(agent) {
                crate::Opened::None => None,
                crate::Opened::Unsure => return Ok(()),
                crate::Opened::Bind(destination) => Some(destination),
                crate::Opened::BindAfter {
                    destination,
                    started,
                } => self
                    .control
                    .process_gone(&started)
                    .gone
                    .then_some(destination),
                crate::Opened::Adopt(destination) => {
                    adopted = true;
                    Some(destination)
                }
            },
        };
        // A chat the platform opened for this agent's launch, not one already
        // its conversation's or adopted from the owner.
        let opened =
            !adopted && original_destination.is_some() && self.session_destination(agent).is_none();
        // A chat the platform opened for this agent's launch holds its whole
        // life: its replies count from its process's start, so a first reply
        // written before the router saw the agent still comes.
        let cursor = match cursor {
            // Only a provider that reads from a time can; others keep the
            // end, read on the first drain.
            None if opened
                && self.has(agent.provider.as_str(), Capability::Transcripts)
                && self.has(agent.provider.as_str(), Capability::ReadsSinceStart) =>
            {
                let cursor = self.cursor_since_start(agent)?;
                Some(cursor)
            }
            cursor => cursor,
        };
        // A chat the platform opened may still be held by the conversation an
        // earlier launch there started. Once that one is over, it gives the
        // chat up: two topics of one chat would refuse its input, and the state
        // would not load.
        let outlived = original_destination
            .as_ref()
            .filter(|_| opened)
            .map(|destination| self.outlived_topics(agent, destination))
            .unwrap_or_default();
        ensure!(
            original_destination.as_ref().is_none_or(|destination| !self
                .state
                .topics
                .iter()
                .enumerate()
                .filter(|(index, _)| revived != Some(*index) && !outlived.contains(index))
                .any(|(_, topic)| topic.destination.as_ref() == Some(destination))),
            "Original topic is already bound"
        );
        let group = self.project_group(agent)?;
        self.active()?;
        let mut topic = Topic {
            provider: agent.provider.to_string(),
            conversation_key: agent.conversation_key.clone(),
            process_key: agent.process_key.clone(),
            session_known: !agent.session_id.is_empty(),
            pending: if original_destination.is_some() {
                None
            } else {
                Some(Pending::Create)
            },
            retired_input: None,
            retired_operations: Vec::new(),
            destination: original_destination,
            // A chat the platform opened has the platform's placeholder name:
            // none recorded, so the agent's name is applied once bound.
            name: if opened || adopted {
                String::new()
            } else if self.transport.status_root().is_some() {
                stable_topic_name(agent, master)
            } else {
                topic_name(agent, master)
            },
            rename: None,
            rename_after_ms: None,
            closed: false,
            deleted: false,
            superseded: false,
            worker: None,
            early_keys: agent.early_keys.clone(),
            process_key_spent: agent.process_key_spent,
            closing: false,
            state: None,
            observed_ms: None,
            cursor,
            supported: None,
            unplugged_told: false,
            progress: Vec::new(),
            question_id: None,
            question_pending: false,
            question_menus: Vec::new(),
            approvals: Vec::new(),
            _approval: serde::de::IgnoredAny,
            dialog: None,
            running: None,
            card: None,
            control: None,
            latest_reply: None,
            final_reference: None,
            _speech_intent: serde::de::IgnoredAny,
            project: String::new(),
            title: String::new(),
            replies: Vec::new(),
        };
        for index in outlived {
            self.release_chat(index);
        }
        let index = if let Some(index) = revived {
            // The deleted topic's no-replay watermarks stay with the conversation.
            topic.retired_operations =
                std::mem::take(&mut self.state.topics[index].retired_operations);
            topic
                .retired_operations
                .retain(|retired| !retired.creates());
            // An inactivity stop belonged to the deleted process and names the deleted
            // topic's place: kept, it would no longer match a topic and the state would be
            // refused on the next start.
            let key = topic.conversation_key.clone();
            self.state
                .idle_stops
                .retain(|stop| stop.conversation_key() != key);
            recovery::follow_chat(&mut topic);
            self.state.topics[index] = topic;
            index
        } else {
            self.state.topics.push(topic);
            self.state.topics.len() - 1
        };
        // A chat given up as never saved leaves its record under this key.
        let index = if self.state.drop_retired().is_empty() {
            index
        } else {
            self.state
                .topics
                .iter()
                .position(|topic| {
                    !topic.superseded && topic.conversation_key == agent.conversation_key
                })
                .context("The new topic is missing")?
        };
        self.save()?;
        if self.state.topics[index].destination.is_none() {
            self.active()?;
            self.commit()?;
            let destination = self
                .transport
                .unrecorded()
                .create_for(&self.state.topics[index].name, group.as_deref(), agent)
                .map_err(|_| {
                    anyhow::anyhow!("Topic creation outcome is uncertain; it will not be replayed")
                })?;
            ensure!(
                valid_destination(&destination)
                    && destination.thread.is_some()
                    && destination.group == group
                    && !self
                        .state
                        .topics
                        .iter()
                        .filter_map(|topic| topic.destination.as_ref())
                        .any(|bound| {
                            bound.channel == destination.channel
                                && bound.thread == destination.thread
                        }),
                "Invalid or duplicate created destination; creation will not be replayed"
            );
            let cursor = self.transport.created_cursor(&destination);
            self.state.topics[index].destination = Some(destination);
            recovery::follow_chat(&mut self.state.topics[index]);
            if let Some(cursor) = cursor {
                ensure!(
                    Some(&cursor.destination) == self.state.topics[index].destination.as_ref(),
                    "Created history cursor destination mismatch"
                );
                self.record_history(&cursor)?;
            }
            self.state.topics[index].pending = None;
            self.save()?;
        }
        Ok(())
    }

    /// The topics in `destination` whose conversation is over: deleted, or its
    /// process proven replaced by `agent`'s. Never one with something of its
    /// own uncertain or waiting.
    fn outlived_topics(&self, agent: &Agent, destination: &Destination) -> Vec<usize> {
        let over = |topic: &Topic| {
            let key = &topic.conversation_key;
            topic.destination.as_ref() == Some(destination)
                && topic.pending.is_none()
                && (topic.deleted
                    || (!self.held_in_memory(key)
                        && !self.state.holds_input(key)
                        && self
                            .control
                            .process_replaced(&topic.process_key, &agent.process_key)))
        };
        (0..self.state.topics.len())
            .filter(|&index| over(&self.state.topics[index]))
            .collect()
    }

    /// The topic of a conversation `agent`'s process left for the one it
    /// shows now with nothing saved: no reply of it in the chat, and nothing
    /// of it uncertain or waiting.
    fn left_unsaved(&mut self, agent: &Agent) -> Option<usize> {
        let left: Vec<(usize, String)> = (0..self.state.topics.len())
            .filter(|&index| {
                let topic = &self.state.topics[index];
                let key = &topic.conversation_key;
                self.usable_for(agent, index)
                    && topic.session_known
                    && topic.process_key == agent.process_key
                    && *key != agent.conversation_key
                    && topic.latest_reply.is_none()
                    && topic.final_reference.is_none()
                    && topic.replies.is_empty()
                    && self
                        .saved
                        .get(key)
                        .is_none_or(|asked| asked.elapsed() >= SAVED_RECHECK)
                    && !self.busy(index)
            })
            .map(|index| (index, self.state.topics[index].conversation_key.clone()))
            .collect();
        left.into_iter()
            .find(|(_, key)| {
                let unsaved =
                    self.control.conversation_unsaved(key, &agent.process_key) == Some(true);
                if !unsaved {
                    self.saved.insert(key.clone(), Instant::now());
                }
                unsaved
            })
            .map(|(index, _)| index)
    }

    /// Whether something of topic `index` is uncertain or waiting, or its chat
    /// would not delete just now: it is not given up for another.
    pub(super) fn busy(&self, index: usize) -> bool {
        let topic = &self.state.topics[index];
        let key = &topic.conversation_key;
        topic.pending.is_some()
            || self.held_in_memory(key)
            || self.state.holds_input(key)
            || self
                .undeletable
                .get(key)
                .is_some_and(|since| since.elapsed() < SAVED_RECHECK)
            || topic.destination.as_ref().is_some_and(|destination| {
                self.recovered.contains(destination)
                    || self
                        .state
                        .spoken
                        .iter()
                        .any(|send| send.destination == *destination)
            })
    }

    /// Deletes a chat, remembering one that would not go.
    fn delete_chat_of(&mut self, index: usize, why: &'static str) -> Result<()> {
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return Ok(());
        };
        self.active()?;
        let deleted = self.effect()?.delete_topic(&destination).context(why);
        if deleted.is_err() {
            let key = self.state.topics[index].conversation_key.clone();
            self.undeletable.insert(key, Instant::now());
        }
        deleted
    }

    /// Deletes topic `index`'s chat, keeping the record of its conversation:
    /// retired, so the conversation gets a chat if it is listed again.
    fn drop_chat(&mut self, index: usize) -> Result<()> {
        self.delete_chat_of(index, "Deleting the chat of a conversation never saved")?;
        self.release_chat(index);
        self.state.topics[index].superseded = true;
        self.save()
    }

    /// Topic `index` gives up its chat and stays as the deleted record of its
    /// conversation, with its receipts.
    fn release_chat(&mut self, index: usize) {
        let topic = &mut self.state.topics[index];
        let key = topic.conversation_key.clone();
        let destination = topic.destination.take();
        topic.deleted = true;
        topic.closed = true;
        topic.closing = false;
        topic.forget_delivery();
        topic.progress.clear();
        topic.running = None;
        topic.rename = None;
        topic.rename_after_ms = None;
        topic.card = None;
        topic.control = None;
        topic.question_id = None;
        topic.question_pending = false;
        topic.question_menus.clear();
        if let Some(destination) = destination {
            self.state.drop_idle_records(&destination, &key);
        }
        self.forget_conversation(&key);
    }

    /// What is held in memory of a conversation that no longer has a topic.
    pub(super) fn forget_conversation(&mut self, key: &str) {
        self.questions.remove(key);
        self.handles.remove(key);
        self.synced_titles.remove(key);
        self.archived_names.remove(key);
        self.live_text.remove(key);
    }

    /// Whether topic `index` may stand for `agent`'s conversation.
    fn usable_for(&self, agent: &Agent, index: usize) -> bool {
        let topic = &self.state.topics[index];
        !topic.deleted
            && !topic.superseded
            && topic.pending.is_none()
            && topic.provider == agent.provider
    }

    /// Whether topic `index` names no computer in the coordinator's app, as one
    /// saved before every key did whose worker is not known: what a worker
    /// answers by that key says nothing about the topic's agent.
    pub(super) fn unnamed(&self, index: usize) -> bool {
        self.transport.capabilities().away_from_worker
            && vendetta_protocol::worker_identity(&self.state.topics[index].conversation_key)
                .is_none()
    }

    /// The chat of a conversation that moved to another computer goes on as the one it is there, `key`,
    /// which had the keys `early` before; whether it does.
    pub(super) fn follow_moved(&mut self, key: &str, early: &[String]) -> Result<bool> {
        let its = |topic: &Topic| {
            !topic.superseded && !topic.deleted && !topic.conversation_key.is_empty()
        };
        let mut topics = self.state.topics.iter();
        if topics.any(|topic| !topic.superseded && topic.conversation_key == key) {
            return Ok(false);
        }
        let moved = |topic: &Topic| {
            early.contains(&topic.conversation_key) && moved(&topic.conversation_key, key)
        };
        let mut topics = self.state.topics.iter();
        let Some(index) = topics.position(|topic| its(topic) && moved(topic)) else {
            return Ok(false);
        };
        ensure!(
            self.state.topics[index].pending.is_none(),
            "The chat of a moved agent has an uncertain operation"
        );
        self.carry_over(index, key);
        let topic = &mut self.state.topics[index];
        topic.start_over();
        topic.cursor = None;
        topic.early_keys = early.to_vec();
        self.save()?;
        Ok(true)
    }

    /// Topic `index`'s chat goes on as that of conversation `key`, which the
    /// same process shows now: what is kept by the conversation follows, and
    /// what was read of the old one goes. Nothing of it waits (`busy`).
    fn carry_over(&mut self, index: usize, key: &str) {
        let topic = &mut self.state.topics[index];
        let old = std::mem::replace(&mut topic.conversation_key, key.to_owned());
        if let Some(destination) = topic.destination.clone() {
            self.state.carry_idle_records(&destination, &old, key);
            self.state.carry_launch(&destination, &old, key);
        }
        self.carry_waiting(&old, key);
        self.forget_conversation(&old);
    }

    pub(super) fn rename_topic(&mut self, index: usize, name: String) -> Result<()> {
        self.active()?;
        if self.transport.status_root().is_some()
            || self.state.topics[index]
                .destination
                .as_ref()
                .is_some_and(|destination| destination.thread.is_none())
        {
            return Ok(());
        }
        ensure!(
            self.state.topics[index].pending.is_none(),
            "Topic has an uncertain operation"
        );
        // Cosmetic uncertainty never owns the input/reply checkpoint. An unknown
        // attempted target cannot be verified and must never issue another rename.
        if self.state.topics[index]
            .rename
            .as_ref()
            .is_some_and(|intent| intent.name.is_none())
        {
            return Ok(());
        }
        // Compare final, length-bounded names before allocating or reading the clock.
        if self.state.topics[index].rename.is_none()
            && self.state.topics[index].name.trim() == name.trim()
        {
            return Ok(());
        }
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis(),
        )?;
        if self.state.topics[index]
            .rename_after_ms
            .is_some_and(|after| now < after)
        {
            return Ok(());
        }
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        if let Some(target) = self.state.topics[index]
            .rename
            .as_ref()
            .and_then(|intent| intent.name.clone())
        {
            // Persist the read throttle before querying, including across restart.
            self.state.topics[index].rename_after_ms =
                Some(now.saturating_add(RENAME_RECHECK.as_millis() as i64));
            self.save()?;
            self.active()?;
            match self.effect()?.confirm_rename(&destination, &target) {
                Ok(true) => {
                    self.state.topics[index].name = target;
                    self.state.topics[index].rename = None;
                    self.state.topics[index].rename_after_ms = None;
                    self.save()?;
                }
                Ok(false) => {}
                Err(_) => {
                    eprintln!(
                        "Topic title confirmation failed; rename remains uncertain, routing continues"
                    );
                }
            }
            return self.active();
        }
        self.state.topics[index].rename = Some(RenameIntent {
            name: Some(name.clone()),
        });
        self.state.topics[index].rename_after_ms =
            Some(now.saturating_add(RENAME_RECHECK.as_millis() as i64));
        self.save()?;
        self.active()?;
        match self.delivery()?.rename(&destination, &name) {
            Ok(RenameOutcome::Applied) => {
                self.state.topics[index].name = name;
                self.state.topics[index].rename = None;
                self.state.topics[index].rename_after_ms = None;
                self.save()?;
            }
            Ok(RenameOutcome::Deferred(delay)) => {
                // An explicit rejection is safe to retry, using the latest desired
                // name rather than replaying the rejected target after the delay.
                let delay = delay.max(Duration::from_secs(1));
                // Anchor retry_after to receipt time, not the earlier dispatch;
                // round up milliseconds and freeze rather than truncate overflow.
                let after = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|received| {
                        i64::try_from(
                            received
                                .saturating_add(delay)
                                .as_nanos()
                                .div_ceil(1_000_000),
                        )
                        .ok()
                    })
                    .unwrap_or(i64::MAX);
                self.state.topics[index].rename = None;
                self.state.topics[index].rename_after_ms = Some(after);
                self.save()?;
            }
            Ok(RenameOutcome::Uncertain) => {}
            Err(_) => {
                // Transport errors guarantee dispatch never happened. Keep the
                // cooldown, but do not leave a false uncertain mutation receipt.
                self.state.topics[index].rename = None;
                self.save()?;
                eprintln!("Topic title update failed before dispatch; routing continues");
            }
        }
        self.active()
    }

    pub(super) fn sync_topic(&mut self, index: usize, agent: &Agent, master: bool) -> Result<()> {
        self.absent.remove(&agent.conversation_key);
        ensure!(
            self.state.topics[index].provider == agent.provider,
            "Conversation provider changed; routing is blocked"
        );
        let key = agent.conversation_key.clone();
        self.synced_titles.insert(key.clone(), agent.title.clone());
        self.handles.insert(key, agent.clone());
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        if self.state.topics[index].closed {
            // The same process seen again, as after a worker restart, resumed nothing.
            let resumed = self.state.topics[index].process_key != agent.process_key;
            self.state.topics[index].closed = false;
            self.state.topics[index].closing = false;
            self.save()?;
            if resumed {
                self.status_notice(&destination, "Agent resumed in this conversation.")?;
            }
        }
        let shown = self.shown_state(index, agent);
        let showing = Agent {
            state: shown,
            ..agent.clone()
        };
        let topic = &self.state.topics[index];
        // An agent its terminal has yet to title keeps its conversation's name.
        let name = if agent.title.is_empty() && !master && topic_body(&topic.name).contains(" / ") {
            inactive_topic_name(topic, status_symbol(&showing))
        } else {
            topic_name(&showing, master)
        };
        self.rename_topic(index, name)?;
        if self.state.topics[index].process_key != agent.process_key {
            self.bind_process(index, agent);
            self.save()?;
        }
        // Unresolved topics keep reading so their failures stay visible.
        let due = self.read_due(&agent.process_key)
            || self.state.topics[index].pending.is_some()
            || self.unannounced.contains(&agent.conversation_key)
            || self.any_due_again(&destination)
            || self.young_dialogs.contains_key(&agent.conversation_key)
            || self.terminal_due(&agent.conversation_key);
        if due {
            self.begin_reads(&agent.process_key);
        }
        // A card or update posted mid-turn ends the turn's progress message
        // before the turn's new text is shown.
        self.sync_progress(index, agent, due)?;
        let streaming = self.sync_running(index, agent, due);
        let drained = if due {
            self.drain(index, agent)
        } else {
            Ok(true)
        };
        if self.state.topics[index].pending.is_some() {
            return drained.map(|_| ());
        }
        let question_pending = if due {
            self.sync_question(index, agent, true)?
        } else {
            self.state.topics[index].question_pending
        };
        let approval_shown = if due {
            self.sync_approvals(index, agent)?
        } else {
            !self.state.topics[index].approvals.is_empty()
        };
        if due {
            self.sync_dialog(index, agent)?;
        }
        let state_changed = self.state.topics[index].state != Some(shown);
        let event_changed = self.state.topics[index]
            .observed_ms
            .is_some_and(|previous| agent.updated_ms > previous);
        let terminal_provider = !self.has(agent.provider.as_str(), Capability::Transcripts);
        let completed = terminal_provider
            && !question_pending
            && self.state.topics[index]
                .state
                .is_some_and(|state| state != AgentState::Unknown)
            && matches!(agent.state, AgentState::Idle | AgentState::Input)
            && (state_changed || event_changed);
        if completed {
            let snapshot = self.read_snapshot(agent)?;
            let current = self.target(&agent.conversation_key, false)?;
            ensure!(
                current.id == agent.id
                    && current.process_key == agent.process_key
                    && current.state == agent.state
                    && current.updated_ms == agent.updated_ms,
                "Agent changed while capturing its terminal; snapshot was not sent"
            );
            self.state.topics[index].state = Some(agent.state);
            self.state.topics[index].observed_ms = Some(agent.updated_ms);
            // notice() commits the transition before it sends.
            self.notice(&destination, &format!("{} — {}\nTerminal snapshot (untrusted; not a parsed assistant reply; may include prompts and tool output):\n{}",
                agent.provider, status(agent.state), if snapshot.is_empty() { "(empty)" } else { &snapshot }))?;
        } else if state_changed
            || (terminal_provider && self.state.topics[index].observed_ms != Some(agent.updated_ms))
        {
            self.state.topics[index].state = Some(shown);
            if terminal_provider {
                self.state.topics[index].observed_ms = Some(agent.updated_ms);
            }
            self.save()?;
            // An unknown state is passing, as while an agent resumes: the
            // topic's name shows it, and input refused meanwhile says why.
            if state_changed
                && !question_pending
                && !(shown == AgentState::Approval && approval_shown)
                && !matches!(
                    shown,
                    AgentState::Idle
                        | AgentState::Input
                        | AgentState::Running
                        | AgentState::Unknown
                )
            {
                if shown == AgentState::Approval {
                    self.tell_approval(agent, &destination)?;
                } else {
                    self.notice(&destination, status(shown))?;
                }
            }
        }
        self.tell_unplugged(index, agent, &destination)?;
        if shown != AgentState::Approval {
            self.seen(Ask::Approval, &destination, "")?;
        } else if !approval_shown
            && !question_pending
            && self.due_again(Ask::Approval, &destination, "")
        {
            self.tell_approval(agent, &destination)?;
        }
        // An agent no longer running is shown as listed once its chat has
        // read everything it wrote.
        if due
            && streaming.is_ok()
            && matches!(drained, Ok(true))
            && !matches!(agent.state, AgentState::Running | AgentState::Unknown)
        {
            self.report_shown(agent);
        }
        // A throttled or retrying progress edit still needs later ticks to publish.
        if due
            && streaming.is_ok()
            && matches!(drained, Ok(true))
            && !self
                .live_text
                .get(&agent.conversation_key)
                .is_some_and(|live| {
                    live.next_edit
                        .into_iter()
                        .chain(live.retry_at)
                        .any(|at| Instant::now() < at)
                })
        {
            self.reads_complete(agent);
        }
        streaming.and(drained.map(|_| ()))
    }

    /// Where the replies to what the owner said since the agent's process started begin.
    fn cursor_since_start(&mut self, agent: &Agent) -> Result<String> {
        let read = self.call(
            "read_agent_messages",
            json!({"id": agent.id, "since_start": true}),
        )?;
        ensure!(
            read["id"] == agent.id,
            "Opened chat baseline identity changed"
        );
        let cursor = read["cursor"].as_str();
        let cursor = cursor.filter(|cursor| bounded(cursor, 8192));
        let cursor = cursor.context("Invalid opened chat reply baseline")?;
        Ok(cursor.to_owned())
    }

    /// Says once why a chat stays empty: its terminal runs without the plugin that writes its
    /// transcript, or that can't write. Then no conversation is known of its agent, or one it ran a
    /// turn of has no transcript.
    fn tell_unplugged(
        &mut self,
        index: usize,
        agent: &Agent,
        destination: &Destination,
    ) -> Result<()> {
        if self.state.topics[index].unplugged_told
            || !self.has(agent.provider.as_str(), Capability::PluginTranscripts)
        {
            return Ok(());
        }
        if agent.session_id.is_empty() {
            let since = self.unknown_since.get(&agent.process_key);
            if since.is_none_or(|since| since.elapsed() < UNKNOWN_GRACE) {
                return Ok(());
            }
        } else if !self.stays_unwritten(agent) {
            return Ok(());
        }
        self.state.topics[index].unplugged_told = true;
        self.save()?;
        let name = self.harnesses().name(agent.provider.as_str()).to_owned();
        self.notice(destination, &format!("What is said in this {name} terminal doesn't come here: Vendetta's plugin in it is missing, too old, or can't write. Run `vendetta install {}` on that computer, and restart the terminal if this doesn't help.", agent.provider))
    }

    /// Whether the conversation still has no transcript a while after a turn of it was first seen.
    fn stays_unwritten(&mut self, agent: &Agent) -> bool {
        let key = &agent.conversation_key;
        let ran = matches!(agent.state, AgentState::Running | AgentState::Input);
        match self.unwritten_since.get(key) {
            None if ran => {
                self.unwritten_since
                    .insert(key.clone(), Some(Instant::now()));
                return false;
            }
            Some(Some(since)) if since.elapsed() >= UNKNOWN_GRACE => {}
            _ => return false,
        }
        let read = self.call("read_agent_messages", json!({"id": agent.id}));
        let unwritten = read.map(|read| read["id"] == agent.id && read["unwritten"] == true);
        // Once it is there it stays; one that can't be read now is asked for again.
        let next = unwritten.is_err().then(Instant::now);
        self.unwritten_since.insert(key.clone(), next);
        unwritten.unwrap_or(false)
    }

    /// The topic keeps its last known state until Unknown outlasts the grace.
    /// Input guards still use the live state.
    pub(super) fn shown_state(&mut self, index: usize, agent: &Agent) -> AgentState {
        // A starting agent has no state of its own to keep showing.
        if agent.state != AgentState::Unknown || agent.starting {
            self.unknown_since.remove(&agent.process_key);
            if agent.state != AgentState::Approval {
                self.answered_approvals.remove(&agent.process_key);
            }
            return agent.state;
        }
        // An approval the owner answered is over: never kept through the grace.
        let answered = self.answered_approvals.contains(&agent.process_key);
        let since = *self
            .unknown_since
            .entry(agent.process_key.clone())
            .or_insert_with(Instant::now);
        match self.state.topics[index].state {
            Some(previous)
                if previous != AgentState::Unknown
                    && !(answered && previous == AgentState::Approval)
                    && since.elapsed() < UNKNOWN_GRACE =>
            {
                previous
            }
            _ => AgentState::Unknown,
        }
    }

    /// The history entry that records conversation `key`'s agent as exited.
    pub(super) fn exit_entry(&mut self, key: &str) -> Result<Option<Value>> {
        self.history_entry(key, |entry| entry["exited"] == true)
    }

    /// The history entry of conversation `key` that `is` one looked for.
    pub(super) fn history_entry(
        &mut self,
        key: &str,
        is: impl Fn(&Value) -> bool,
    ) -> Result<Option<Value>> {
        let mut listed = self.call("list_history", json!({"conversation_key": key}))?;
        Ok(listed["entries"]
            .as_array_mut()
            .and_then(|entries| {
                entries
                    .iter_mut()
                    .find(|entry| entry["conversation_key"] == key && is(entry))
            })
            .map(Value::take))
    }

    /// Closes the topic of an agent no longer listed, once every reply it wrote
    /// is sent; false while one is not.
    pub(super) fn archive(&mut self, index: usize) -> Result<bool> {
        // One of another worker's agent, which this side does not list, has not ended.
        let elsewhere = self.transport.capabilities().own_alone
            && vendetta_protocol::worker_identity(&self.state.topics[index].conversation_key)
                .is_some();
        let key = self.state.topics[index].conversation_key.clone();
        if elsewhere || self.unnamed(index) || self.unknown_harness.contains(&key) {
            return Ok(false);
        }
        // A name the owner gave the exited conversation retitles its topic.
        let owner = self.owner_name(&key);
        match &owner {
            Some(title) => self.archived_names.insert(key.clone(), title.clone()),
            None => self.archived_names.remove(&key),
        };
        let topic = &self.state.topics[index];
        if self.idle_exit_unconfirmed(&topic.conversation_key, &topic.process_key) {
            // Discovery absence is not proof that a signaled process actually exited.
            return Ok(false);
        }
        // A restart's old process is no exit while its new one is yet to be listed.
        if !self.state.topics[index].closed && self.restarting(index) {
            return Ok(false);
        }
        // Any other answer than that nothing has it starts the wait anew.
        let absent = self.absent.remove(&key);
        // Its history says first: a worker or sandbox that can't be asked, or not
        // for all it has, proves no exit, so what the chat shows and its open
        // cards stay as they are.
        let mut exited = None;
        if !self.state.topics[index].closed {
            let mut history = match self.call("list_history", json!({"conversation_key": key})) {
                Err(error) if sandboxes::refused(&error).is_some() => {
                    self.unheard.insert(key, Instant::now());
                    return Err(error);
                }
                history => history?,
            };
            let entries = history["entries"].as_array_mut().into_iter().flatten();
            let mut entries: Vec<_> = entries
                .filter(|entry| entry["conversation_key"] == key)
                .collect();
            // It runs, though no list has it, as while its worker starts: no exit either.
            if entries.iter().any(|entry| entry["exited"] == false) {
                return Ok(false);
            }
            let entry = entries.iter_mut().find(|entry| entry["exited"] == true);
            exited = entry.map(|entry| entry.take());
            if exited.is_none() && history["incomplete"] == true {
                self.unheard.insert(key, Instant::now());
                return Ok(false);
            }
        }
        // A live handle finds only a listed agent on another worker or in a sandbox,
        // and one that exited while this router was down has none here.
        let topic = &self.state.topics[index];
        let exited: Option<Agent> = exited
            .filter(|_| topic.cursor.is_some() && topic.session_known)
            .map(|entry| serde_json::from_value(entry).context("Invalid history entry"))
            .transpose()?;
        let named = owner.and_then(|title| named_topic_name(&self.state.topics[index], &title));
        let topic = &self.state.topics[index];
        if let Some(name) = named {
            self.rename_topic(index, name)?;
        } else if self.transport.capabilities().silent_renames
            // Where a rename bumps the topic, only a stale running marker is replaced.
            || (!self.idle_stop_requested(&topic.conversation_key, &topic.process_key)
                && (topic.name.starts_with("▶ ") || topic.name.starts_with("▷ ")))
        {
            self.rename_topic(index, inactive_topic_name(&self.state.topics[index], "■"))?;
        }
        if self.state.topics[index].closed {
            return Ok(true);
        }
        ensure!(
            self.state.topics[index].pending.is_none(),
            "Agent topic has an uncertain operation"
        );
        // What it still asked can be answered only by a message now, which
        // resumes the conversation.
        self.retire_asks(
            index,
            crate::app_wire::Answerable::message(crate::app_wire::UnanswerableReason::Exited),
        )?;
        let key = self.state.topics[index].conversation_key.clone();
        // Elsewhere: in a sandbox, on another worker, or shared.
        let lost = exited.is_none()
            && (vendetta_protocol::sandbox_identity(&key).is_some()
                || vendetta_protocol::worker_identity(&key).is_some()
                || vendetta_protocol::peer_identity(&key).is_some());
        let agent = exited.or_else(|| self.handles.get(&key).cloned());
        let mut nowhere = lost && agent.is_none() && self.state.topics[index].cursor.is_some();
        if let Some(agent) = agent {
            match self.drain_replies(index, &agent) {
                Ok(Drained::All) => {}
                // Held back, its process has not ended yet: read again once it has.
                Ok(Drained::Held | Drained::Partly) => return Ok(false),
                // Nothing has a word of it left to read, as of an agent closed
                // before its first message.
                Err(error)
                    if lost
                        && sandboxes::not_there(&error)
                        && self.state.topics[index].progress.is_empty() =>
                {
                    self.unread.remove(&key);
                    nowhere = true;
                }
                // A stopped or unreachable sandbox cannot hand over the rest of
                // its transcript yet: the topic waits for it, untouched.
                Err(error) if sandboxes::refused(&error).is_some() => return Ok(false),
                Err(error) => return Err(error),
            }
        } else if !self.state.topics[index].progress.is_empty() {
            // Never discard a partial reply.
            bail!(
                "Exited agent lacks a known handle for its partial final reply; topic remains open"
            );
        }
        if nowhere {
            let since = absent.unwrap_or_else(Instant::now);
            if since.elapsed() < self.absent_wait {
                self.absent.insert(key, since);
                return Ok(false);
            }
        }
        self.state.topics[index].closing = true;
        self.state.topics[index].closed = true;
        self.save()?;
        self.handles.remove(&key);
        self.synced_titles.remove(&key);
        self.archived_names.remove(&key);
        self.live_text.remove(&key);
        Ok(true)
    }
}

/// The process a host agent's key names, on whichever worker.
fn process_of(key: &str) -> Option<(&str, &str, u32, &str)> {
    vendetta_protocol::process_identity(vendetta_protocol::on_its_worker(key))
}

/// Whether two keys name one conversation at two computers.
fn moved(one: &str, other: &str) -> bool {
    let own = |key: &str| {
        let own = vendetta_protocol::worker_identity(key).map_or(key, |(_, own)| own);
        vendetta_protocol::conversation_identity(own).map(|_| own.to_owned())
    };
    one != other && own(one).is_some_and(|key| own(other) == Some(key))
}
