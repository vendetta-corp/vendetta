//! Topics: adopting live agents, renaming and archiving their topics, and showing a conversation's history and prompts.

use super::{running::Drained, *};

/// How soon a conversation a process left is asked about again, a chat that
/// would not delete is tried again, and the enrolled workers are read again.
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
            if fresh.contains(&index)
                || topic.closed
                || topic.pending.is_some()
                || topic
                    .destination
                    .as_ref()
                    .is_some_and(|destination| self.notice_pending(destination))
            {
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
        if let Some(index) = self
            .state
            .projects
            .iter()
            .position(|group| group.project == project)
        {
            return self.state.projects[index].id.clone().map(Some).context(
                "Project category creation outcome is uncertain; it will not be replayed",
            );
        }
        ensure!(
            self.state.projects.len() < MAX_PROJECTS,
            "Messaging project limit reached"
        );
        let group = ProjectGroup {
            project: project.into(),
            name: name.into(),
            id: None,
            named: true,
        };
        let shown = crate::project_label(group.shown()).into_owned();
        self.state.projects.push(group);
        self.save()?;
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
        self.state.projects.last_mut().expect("claimed project").id = Some(id.clone());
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

    pub(crate) fn adopt(&mut self, agent: &Agent, master: bool) -> Result<()> {
        if self.state.topics.iter().any(|topic| {
            recovery::quarantined_create(topic)
                && (topic.conversation_key == agent.conversation_key
                    || (!topic.session_known && topic.process_key == agent.process_key))
        }) {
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
                        && vendetta_protocol::process_identity(&topic.process_key)
                            .zip(vendetta_protocol::process_identity(&agent.process_key))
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
        // A retired second topic is not the conversation's: listed again under
        // its form, the topic that holds the conversation takes that form back.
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
        let exact = revived
            .is_none()
            .then(|| {
                self.state.topics.iter().position(|topic| {
                    !topic.superseded && topic.conversation_key == agent.conversation_key
                })
            })
            .flatten();
        // The same conversation under the other form of its key, as the relay
        // moved: its topic takes this key, and no second topic is made. Of
        // two topics made before this was so, the one holding the key listed
        // now is the chat in use, and the others go.
        if revived.is_none() {
            let twins: Vec<usize> = (0..self.state.topics.len())
                .filter(|&index| exact != Some(index) && self.other_form_of(agent, index))
                .collect();
            match exact {
                None => {
                    let newest = twins
                        .into_iter()
                        .max_by_key(|&index| (self.activity(index), index));
                    if let Some(kept) = newest {
                        self.rekey(kept, &agent.conversation_key);
                        self.state.drop_retired_twins();
                        self.save()?;
                        return self.adopt(agent, master);
                    }
                }
                Some(kept) if self.usable_for(agent, kept) && !self.busy(kept) => {
                    let mut merged = false;
                    for twin in twins {
                        if self.busy(twin) {
                            continue;
                        }
                        let form = self.state.topics[twin].conversation_key.clone();
                        self.merge(kept, twin, form)?;
                        merged = true;
                    }
                    if merged {
                        self.save()?;
                    }
                }
                Some(_) => {}
            }
        }
        if revived.is_none() && exact.is_none() && self.waits_as_other_form(agent) {
            return Ok(());
        }
        // A conversation its live process left with nothing saved in it, as by
        // Claude's /resume right after a start: its chat goes on as this one's,
        // or goes when this one has its own.
        if !agent.session_id.is_empty()
            && let Some(left) = self.left_unsaved(agent)
        {
            if exact.is_none() && revived.is_none() {
                self.rekey(left, &agent.conversation_key);
                self.state.topics[left].hold(agent);
                self.state.topics[left].start_over();
                self.state.drop_retired_twins();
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
            .flatten();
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
                let old_key = self.state.topics[index].conversation_key.clone();
                self.handles.remove(&old_key);
                self.synced_titles.remove(&old_key);
                self.archived_names.remove(&old_key);
                self.live_text.remove(&old_key);
                let topic = &mut self.state.topics[index];
                topic.hold(agent);
                topic.session_known = true;
                topic.start_over();
                self.save()?;
                return Ok(());
            }
        }
        if let Some(index) = exact {
            ensure!(
                self.state.topics[index].provider == agent.provider,
                "Conversation provider changed; routing is blocked"
            );
            // A topic bound by an unwrapped key before the relay's id was known
            // is that relay's own: recorded, so the wrapped form finds it later.
            if self.state.topics[index].worker.is_none()
                && let Some(worker) = self.own_worker(&agent.conversation_key)
            {
                self.state.topics[index].worker = Some(worker);
                self.save()?;
            }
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
        if self.has(agent.provider.as_str(), Capability::Transcripts) && agent.session_id.is_empty()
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
                crate::Opened::Hold => return Ok(()),
                crate::Opened::Bind(destination) => Some(destination),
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
                let read = self.call(
                    "read_agent_messages",
                    json!({"id": agent.id, "since_start": true}),
                )?;
                ensure!(
                    read["id"] == agent.id,
                    "Opened chat baseline identity changed"
                );
                // Its turns all come as replies: a backfill would show them twice.
                self.history_shown.insert(agent.conversation_key.clone());
                Some(
                    read["cursor"]
                        .as_str()
                        .filter(|cursor| bounded(cursor, 8192))
                        .context("Invalid opened chat reply baseline")?
                        .to_owned(),
                )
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
        if vendetta_protocol::worker_identity(&agent.conversation_key).is_none() {
            // Whose own it is, said with it: the app may be relayed elsewhere later.
            self.learn_fleet();
        }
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
            worker: self.own_worker(&agent.conversation_key),
            early_keys: agent.early_keys.clone(),
            process_key_spent: agent.process_key_spent,
            closing: false,
            state: None,
            observed_ms: None,
            cursor,
            supported: None,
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
        let index = if self.state.drop_retired_twins().is_empty() {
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
                    && !self.names_otherwise(agent, index)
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
    fn busy(&self, index: usize) -> bool {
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
                self.notice_pending(destination)
                    || self.recovered.contains(destination)
                    || self
                        .state
                        .spoken
                        .iter()
                        .any(|send| send.destination == *destination)
            })
    }

    /// How lately topic `index`'s chat was written to, as far as its platform
    /// and its receipts tell.
    fn activity(&self, index: usize) -> Option<u64> {
        let topic = &self.state.topics[index];
        let destination = topic.destination.as_ref();
        let consumed = self
            .state
            .history
            .iter()
            .find(|cursor| Some(&cursor.destination) == destination)
            .map(|cursor| cursor.message_id);
        topic
            .latest_reply
            .iter()
            .chain(topic.replies.iter().map(|reply| &reply.message_id))
            .filter_map(|id| id.parse().ok())
            .chain(consumed)
            .chain(destination.and_then(|destination| self.transport.chat_activity(destination)))
            .max()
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
    fn forget_conversation(&mut self, key: &str) {
        self.questions.remove(key);
        self.handles.remove(key);
        self.synced_titles.remove(key);
        self.archived_names.remove(key);
        self.live_text.remove(key);
        self.history_shown.remove(key);
        self.history_retry.remove(key);
    }

    /// The worker an unwrapped key bound now belongs to: this endpoint's.
    fn own_worker(&self, key: &str) -> Option<String> {
        vendetta_protocol::worker_identity(key)
            .is_none()
            .then(|| self.fleet_id.clone())
            .flatten()
    }

    /// Topic `index`'s conversation as every endpoint of the fleet names it.
    fn topic_fleet_form(&self, index: usize) -> String {
        let topic = &self.state.topics[index];
        fleet_form(
            &topic.conversation_key,
            topic.worker.as_deref().or(self.fleet_id.as_deref()),
        )
    }

    /// Whether topic `index` may stand for `agent`'s conversation.
    fn usable_for(&self, agent: &Agent, index: usize) -> bool {
        let topic = &self.state.topics[index];
        !topic.deleted
            && !topic.superseded
            && topic.pending.is_none()
            && topic.provider == agent.provider
    }

    /// Whether topic `index` holds `agent`'s conversation under another form of its key.
    fn other_form_of(&self, agent: &Agent, index: usize) -> bool {
        self.usable_for(agent, index) && self.names_otherwise(agent, index)
    }

    /// Whether a topic with something uncertain holds `agent`'s conversation
    /// under another form of its key: it takes this one once that is settled.
    fn waits_as_other_form(&self, agent: &Agent) -> bool {
        self.state.topics.iter().enumerate().any(|(index, topic)| {
            !topic.deleted
                && !topic.superseded
                && topic.pending.is_some()
                && topic.provider == agent.provider
                && self.names_otherwise(agent, index)
        })
    }

    fn names_otherwise(&self, agent: &Agent, index: usize) -> bool {
        self.state.topics[index].conversation_key != agent.conversation_key
            && self.topic_fleet_form(index)
                == fleet_form(&agent.conversation_key, self.fleet_id.as_deref())
    }

    /// Each topic goes by its keys as the worker the coordinator's app is
    /// relayed through names them now. Asked by the plain key of the worker a
    /// topic was bound on, another would answer from its own history and
    /// processes: that an agent it never ran has exited, or that nothing is
    /// known of it. A worker's own endpoint has only its own by plain keys,
    /// whatever id its coordinator gave it.
    pub(super) fn follow_relay(&mut self, agents: &[Agent]) -> Result<()> {
        let open = |topic: &Topic| !topic.deleted && !topic.superseded;
        let listed = |key: &str| agents.iter().any(|agent| agent.conversation_key == key);
        let relayed = self.transport.capabilities().away_from_worker;
        // A topic listed plainly is the relay's own; one bound plainly that the
        // listing does not name may be another worker's by now.
        let unsure = relayed
            && (self.fleet_id.is_none()
                || self.state.topics.iter().any(|topic| {
                    open(topic)
                        && topic.worker.is_some()
                        && if listed(&topic.conversation_key) {
                            topic.worker != self.fleet_id
                        } else {
                            !topic.closed || topic.pending.is_some()
                        }
                }));
        if unsure {
            self.learn_fleet();
        }
        let Some(here) = self.fleet_id.clone() else {
            return Ok(());
        };
        let mut result = Ok(());
        let mut moved = false;
        let left = if relayed {
            self.left_behind(agents, &here)
        } else {
            Default::default()
        };
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            if !open(topic) {
                continue;
            }
            let full = left
                .get(&index)
                .cloned()
                .unwrap_or_else(|| fleet_form(&topic.conversation_key, topic.worker.as_deref()));
            if !relayed || (listed(&topic.conversation_key) && !listed(&full)) {
                // Its own under an id it had in another fleet, or before it joined again.
                if topic.worker.as_ref().is_some_and(|worker| *worker != here) {
                    self.state.topics[index].worker = Some(here.clone());
                    moved = true;
                }
                continue;
            }
            let key = match vendetta_protocol::worker_identity(&full) {
                Some((worker, own)) if worker == here => own.to_owned(),
                _ => full,
            };
            if key == topic.conversation_key {
                continue;
            }
            let other = self
                .state
                .topics
                .iter()
                .position(|other| open(other) && other.conversation_key == key);
            // Two topics of one conversation become one, as when its agent is
            // listed (`adopt`), once neither has anything uncertain or waiting:
            // the chat of the listed key, which is the one in use, else the one
            // written to last.
            if let Some(other) = other {
                if topic.provider != self.state.topics[other].provider
                    || self.busy(index)
                    || self.busy(other)
                {
                    continue;
                }
                let own = topic.conversation_key.clone();
                let keep_other = match (listed(&own), listed(&key)) {
                    (false, true) => true,
                    (true, false) => false,
                    _ => (self.activity(other), other) > (self.activity(index), index),
                };
                let (kept, gone) = if keep_other {
                    (other, index)
                } else {
                    (index, other)
                };
                if let Err(error) = self.merge(kept, gone, own) {
                    result = result.and(Err(error));
                    continue;
                }
                moved = true;
                // What its agent wrote to the deleted chat it has still to
                // read, even one closed before: closed again once it has.
                let worker = self.own_worker(&key);
                let kept = &mut self.state.topics[kept];
                kept.closed = false;
                kept.closing = false;
                if keep_other {
                    kept.worker = worker;
                    continue;
                }
            }
            self.rekey(index, &key);
            moved = true;
        }
        if moved {
            self.state.drop_retired_twins();
            self.save()?;
        }
        result
    }

    /// Where each chat left behind goes on, by topic: one bound by a plain key
    /// before its worker was recorded, or under the id of a worker no longer in
    /// the fleet, that no listing names, while an enrolled worker lists its
    /// conversation or holds another chat of it. Its wrapped key there.
    fn left_behind(&mut self, agents: &[Agent], here: &str) -> HashMap<usize, String> {
        use vendetta_protocol::worker_identity;
        let open = |topic: &&Topic| !topic.deleted && !topic.superseded;
        // Each conversation's wrapped forms, a listed one first.
        let mut forms: HashMap<String, Vec<String>> = HashMap::new();
        let listed = agents
            .iter()
            .map(|agent| fleet_form(&agent.conversation_key, Some(here)));
        let held = self
            .state
            .topics
            .iter()
            .filter(open)
            .map(|topic| fleet_form(&topic.conversation_key, topic.worker.as_deref()));
        for form in listed.chain(held) {
            if let Some((_, own)) = worker_identity(&form) {
                forms.entry(own.to_owned()).or_default().push(form);
            }
        }
        let worker = |key: &str| worker_identity(key).map(|(worker, _)| worker.to_owned());
        let stale: Vec<(usize, Option<String>, &Vec<String>)> = self
            .state
            .topics
            .iter()
            .enumerate()
            .filter(|(_, topic)| open(topic))
            .filter_map(|(index, topic)| {
                let key = &topic.conversation_key;
                let bound = worker(key);
                if (bound.is_none() && topic.worker.is_some())
                    || agents.iter().any(|agent| agent.conversation_key == *key)
                {
                    return None;
                }
                let own = worker_identity(key).map_or(key.as_str(), |(_, own)| own);
                let others = forms.get(own)?;
                others
                    .iter()
                    .any(|form| worker(form) != bound)
                    .then_some((index, bound, others))
            })
            .collect();
        if stale.is_empty() {
            return HashMap::new();
        }
        let moves = |enrolled: &HashSet<String>| -> HashMap<usize, String> {
            let in_fleet = |id: &str| id == here || enrolled.contains(id);
            stale
                .iter()
                .filter(|(_, bound, _)| bound.as_deref().is_none_or(|id| !in_fleet(id)))
                .filter_map(|(index, bound, others)| {
                    let form = others.iter().find(|form| {
                        let other = worker(form);
                        other != *bound && other.as_deref().is_some_and(in_fleet)
                    })?;
                    Some((*index, form.clone()))
                })
                .collect()
        };
        // The list as last read says when nothing moves; what would move is
        // read afresh, as a worker may have enrolled since.
        if let Some((asked, enrolled)) = &self.enrolled
            && asked.elapsed() < SAVED_RECHECK
            && enrolled
                .as_ref()
                .is_none_or(|enrolled| moves(enrolled).is_empty())
        {
            return HashMap::new();
        }
        // Without the coordinator's list, no worker is known to have left.
        let enrolled = self
            .call("list_workers", json!({}))
            .ok()
            .and_then(|listed| {
                let workers = listed["workers"].as_array()?;
                Some(
                    workers
                        .iter()
                        .filter_map(|worker| worker["id"].as_str().map(str::to_owned))
                        .collect::<HashSet<_>>(),
                )
            });
        let found = enrolled.as_ref().map(moves).unwrap_or_default();
        self.enrolled = Some((Instant::now(), enrolled));
        found
    }

    /// Whether topic `index` still goes by the plain key of a worker that the
    /// coordinator's app is not known to be relayed through now: what the
    /// relay answers by that key says nothing about the topic's agent.
    pub(super) fn elsewhere(&self, index: usize) -> bool {
        let topic = &self.state.topics[index];
        self.transport.capabilities().away_from_worker
            && topic.worker.is_some()
            && topic.worker != self.fleet_id
            && vendetta_protocol::worker_identity(&topic.conversation_key).is_none()
    }

    /// Topic `index` now goes by `key`: what it keeps by its keys follows, what
    /// waits in memory too, and what was read by its old key goes.
    fn rekey(&mut self, index: usize, key: &str) {
        let worker = self.own_worker(key);
        let topic = &mut self.state.topics[index];
        let old = std::mem::replace(&mut topic.conversation_key, key.to_owned());
        topic.worker = worker;
        let process = same_form(&topic.process_key, key);
        let before = std::mem::replace(&mut topic.process_key, process.clone());
        for early in &mut topic.early_keys {
            *early = same_form(early, key);
        }
        if let Some(since) = self.restarts.remove(&before) {
            self.restarts.insert(process, since);
        }
        if let Some(Pending::Resume {
            previous_process, ..
        }) = &mut topic.pending
        {
            *previous_process = same_form(previous_process, key);
        }
        if let Some(running) = &mut topic.running {
            running.process_key = same_form(&running.process_key, key);
        }
        // What it asks is still the same agent's: its cards stay.
        for menu in &mut topic.approvals {
            menu.process_key = same_form(&menu.process_key, key);
        }
        if let Some(dialog) = &mut topic.dialog {
            dialog.process_key = same_form(&dialog.process_key, key);
        }
        if let Some(control) = &mut topic.control {
            control.process_key = same_form(&control.process_key, key);
        }
        topic.final_reference = topic
            .final_reference
            .take()
            .and_then(|reference| sandboxes::final_for_key(&reference, key));
        if let Some(destination) = topic.destination.clone() {
            self.state.rekey_idle_records(&destination, &old, key);
            self.state.rekey_launch(&destination, &old, key);
        }
        self.rekey_waiting(&old, key);
        self.handles.remove(&old);
        self.synced_titles.remove(&old);
        self.archived_names.remove(&old);
        self.live_text.remove(&old);
        for read in [old.as_str(), key] {
            self.history_shown.remove(read);
            self.history_retry.remove(read);
        }
    }

    /// Topic `gone`, a second one of the conversation topic `kept` holds: its
    /// chat goes, keeping `form` (`retire_duplicate`). Where it was written to
    /// last, `kept` reads on from where it had read to, so no reply comes twice.
    fn merge(&mut self, kept: usize, gone: usize, form: String) -> Result<()> {
        let ahead = self.activity(gone) > self.activity(kept);
        let cursor = self.state.topics[gone].cursor.clone().filter(|_| ahead);
        self.retire_duplicate(gone, form)?;
        if cursor.is_some() {
            self.state.topics[kept].cursor = cursor;
        }
        Ok(())
    }

    /// Topic `gone`, a second one of a conversation another topic holds: its
    /// chat is deleted, and it keeps `keep`, a form of the key no listing names
    /// now, so it is never revived for the conversation. Once the
    /// conversation's topic takes that form back, it goes
    /// ([`State::drop_retired_twins`]).
    fn retire_duplicate(&mut self, gone: usize, keep: String) -> Result<()> {
        self.delete_chat_of(gone, "Deleting a second chat of one conversation")?;
        let key = self.state.topics[gone].conversation_key.clone();
        // What its deleted chat held goes with it; a root binding names its new key.
        if let Some(destination) = self.state.topics[gone].destination.clone() {
            self.state.drop_idle_records(&destination, &key);
            self.state.rekey_launch(&destination, &key, &keep);
        }
        let topic = &mut self.state.topics[gone];
        if !topic.session_known {
            keep.clone_into(&mut topic.process_key);
        }
        topic.conversation_key = keep;
        topic.deleted = true;
        topic.superseded = true;
        topic.forget_delivery();
        topic.closed = true;
        topic.progress.clear();
        topic.running = None;
        self.forget_conversation(&key);
        Ok(())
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

    /// Once per conversation and process, for transports without their own history.
    /// Failures only cost the backfill; routing never depends on it.
    pub(super) fn show_history(&mut self, destination: &Destination, agent: &Agent) {
        if !self.transport.capabilities().wants_history
            || !self.has(agent.provider.as_str(), Capability::Transcripts)
            || !self.history_due(&agent.conversation_key)
            || !self.history_shown.insert(agent.conversation_key.clone())
        {
            return;
        }
        let result = self
            .call(
                "read_agent_history",
                // The app always shows thinking, marked for each device to show or hide.
                json!({"id": agent.id, "responses": true, "reasoning": true}),
            )
            .and_then(|value| {
                Ok(serde_json::from_value::<Vec<crate::HistoryEntry>>(
                    value["messages"].clone(),
                )?)
            })
            .and_then(|mut entries| {
                self.label_prompts(&agent.conversation_key, &mut entries);
                // A sandbox's files are inside it; its replies show as text.
                if self.transport.capabilities().takes_media && agent.sandbox.is_none() {
                    for entry in entries
                        .iter_mut()
                        .filter(|entry| !entry.owner && !entry.response)
                    {
                        entry.files = crate::replies::reply_files(&entry.text, &agent.cwd);
                    }
                }
                self.effect()
                    .and_then(|transport| transport.show_history(destination, &entries))
            });
        match result {
            Ok(()) => {
                self.history_retry.remove(&agent.conversation_key);
                if let Some(transport) = self.effect_or_skip() {
                    transport.history_failed(destination, false);
                }
            }
            Err(error) if error.downcast_ref::<crate::HistoryDeferred>().is_some() => {
                // Over this tick's budget: shown on a later one.
                self.history_shown.remove(&agent.conversation_key);
            }
            Err(error) => {
                // A sandbox or harness restarting, a link down: the chat would
                // stay without its history, so it is read again later.
                let after = self.history_failed(&agent.conversation_key);
                if let Some(transport) = self.effect_or_skip() {
                    transport.history_failed(destination, true);
                }
                eprintln!(
                    "Conversation history unavailable for an app topic ({}), read again in {} s: {error:#}",
                    crate::router::delivery_diagnostics::cause_of(&error),
                    after.as_secs()
                );
            }
        }
    }

    /// Whether a chat's history may be read now: not waiting after a failed read.
    fn history_due(&self, key: &str) -> bool {
        self.history_retry
            .get(key)
            .is_none_or(|(due, _)| Instant::now() >= *due)
    }

    /// A chat's history read failed: it is read again after a wait that doubles
    /// with each failure in a row. Returns the wait.
    fn history_failed(&mut self, key: &str) -> Duration {
        self.history_shown.remove(key);
        let failures = self
            .history_retry
            .get(key)
            .map_or(0, |(_, failures)| *failures);
        let after = HISTORY_RETRY
            .saturating_mul(1 << failures.min(12))
            .min(HISTORY_RETRY_MAX);
        self.history_retry
            .insert(key.to_owned(), (Instant::now() + after, failures + 1));
        after
    }

    /// The owner's Retry: each chat's history is read again now, a live
    /// agent's at once, an exited one's with the next few; a chat with no
    /// failed read waiting says so at once.
    pub(super) fn retry_history(&mut self, agents: &[Agent]) {
        for destination in self.transport.unrecorded().take_history_retries() {
            let Some(key) = self
                .state
                .topics
                .iter()
                .find(|topic| topic.destination.as_ref() == Some(&destination))
                .map(|topic| topic.conversation_key.clone())
            else {
                if let Some(transport) = self.effect_or_skip() {
                    transport.history_failed(&destination, false);
                }
                continue;
            };
            if self.history_retry.remove(&key).is_none() {
                // Read since, or never failed in this process.
                if let Some(transport) = self.effect_or_skip() {
                    transport.history_failed(&destination, false);
                }
                continue;
            }
            self.history_shown.remove(&key);
            if let Some(agent) = agents.iter().find(|agent| agent.conversation_key == key) {
                let agent = agent.clone();
                self.show_history(&destination, &agent);
            }
        }
    }

    /// Every chat waiting after a failed history read is due now.
    #[cfg(feature = "testing")]
    pub fn retry_history_now(&mut self) {
        let now = Instant::now();
        for (due, _) in self.history_retry.values_mut() {
            *due = now;
        }
    }

    /// A chat whose conversation has exited shows its history too, read once
    /// from its transcript, so a device that comes after a restart sees it;
    /// a few chats a tick. Failures only cost the backfill; a sandbox that
    /// cannot answer now is asked again later.
    pub(super) fn show_exited_history(&mut self, agents: &[Agent]) {
        if !self.transport.capabilities().wants_history {
            return;
        }
        let harnesses = self.harnesses().clone();
        let waiting: Vec<(String, String, Destination)> = self
            .state
            .topics
            .iter()
            .filter(|topic| {
                !topic.deleted
                    && !topic.superseded
                    && harnesses.has(&topic.provider, Capability::Transcripts)
                    && !self.history_shown.contains(&topic.conversation_key)
                    && self.history_due(&topic.conversation_key)
                    && !agents
                        .iter()
                        .any(|agent| agent.conversation_key == topic.conversation_key)
            })
            .filter_map(|topic| {
                Some((
                    topic.conversation_key.clone(),
                    topic.process_key.clone(),
                    topic.destination.clone()?,
                ))
            })
            .take(EXITED_HISTORY_PER_TICK)
            .collect();
        for (key, process_key, destination) in waiting {
            self.history_shown.insert(key.clone());
            let result = (|| -> Result<()> {
                let listed = self.call("list_history", json!({"conversation_key": key}))?;
                let entries = listed["entries"].as_array().cloned().unwrap_or_default();
                let Some(entry) = entries
                    .iter()
                    .filter(|entry| entry["conversation_key"] == key.as_str())
                    .find(|entry| entry["process_key"] == process_key.as_str())
                    .or_else(|| {
                        entries
                            .iter()
                            .find(|entry| entry["conversation_key"] == key.as_str())
                    })
                else {
                    return Ok(());
                };
                let id = entry["id"]
                    .as_str()
                    .context("A history entry without an id")?;
                let read = self.call(
                    "read_agent_history",
                    json!({"id": id, "responses": true, "reasoning": true}),
                )?;
                let mut messages: Vec<crate::HistoryEntry> =
                    serde_json::from_value(read["messages"].clone())?;
                self.label_prompts(&key, &mut messages);
                // A sandbox's files are inside it; its replies show as text.
                let cwd = entry["cwd"].as_str().unwrap_or_default();
                if self.transport.capabilities().takes_media
                    && entry.get("sandbox").is_none_or(Value::is_null)
                    && !cwd.is_empty()
                {
                    for message in messages
                        .iter_mut()
                        .filter(|message| !message.owner && !message.response)
                    {
                        message.files = crate::replies::reply_files(&message.text, Path::new(cwd));
                    }
                }
                self.effect()
                    .and_then(|transport| transport.show_history(&destination, &messages))
            })();
            match result {
                Ok(()) => {
                    self.history_retry.remove(&key);
                    if let Some(transport) = self.effect_or_skip() {
                        transport.history_failed(&destination, false);
                    }
                }
                Err(error) if error.downcast_ref::<crate::HistoryDeferred>().is_some() => {
                    // Over this tick's budget: later.
                    self.history_shown.remove(&key);
                }
                Err(error) => {
                    let after = self.history_failed(&key);
                    if let Some(transport) = self.effect_or_skip() {
                        transport.history_failed(&destination, true);
                    }
                    if sandboxes::refused(&error).is_none() {
                        eprintln!(
                            "An exited chat's history is unavailable, read again in {} s: {error:#}",
                            after.as_secs()
                        );
                    }
                }
            }
        }
    }

    /// The newest prompts, as the Master or the agent's terminal sent them,
    /// join a chat that shows history once their turn is seen; one the chat
    /// sent or already shows stays as it is.
    pub(super) fn show_prompts(&mut self, destination: &Destination, agent: &Agent) {
        if !self.transport.capabilities().wants_history
            || !self.has(agent.provider.as_str(), Capability::Transcripts)
        {
            return;
        }
        let result = self
            .call(
                "read_agent_history",
                json!({"id": agent.id, "limit": PROMPT_HISTORY}),
            )
            .and_then(|value| {
                Ok(serde_json::from_value::<Vec<crate::HistoryEntry>>(
                    value["messages"].clone(),
                )?)
            })
            .and_then(|entries| {
                let mut prompts: Vec<_> = entries.into_iter().filter(|entry| entry.owner).collect();
                self.label_prompts(&agent.conversation_key, &mut prompts);
                self.effect()?.show_history(destination, &prompts)
            });
        if let Err(error) = result {
            eprintln!("Agent prompts unavailable for an app topic: {error:#}");
        }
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
        self.show_history(&destination, agent);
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
            // The transition and send intent are committed together by notice().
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
                    self.approval_send(agent, |router| router.notice(&destination, status(shown)))?;
                } else {
                    self.notice(&destination, status(shown))?;
                }
            }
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
            self.reads_complete(&agent.process_key);
        }
        streaming.and(drained.map(|_| ()))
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

    /// Topic `index`'s agent as the worker's history has it once it exited. A
    /// live handle finds only a listed agent on another worker or in a sandbox,
    /// and one that exited while this router was down has none here.
    fn exited_agent(&mut self, index: usize) -> Result<Option<Agent>> {
        let topic = &self.state.topics[index];
        if topic.cursor.is_none() || !topic.session_known {
            return Ok(None);
        }
        let key = topic.conversation_key.clone();
        self.exit_entry(&key)?
            .map(|entry| serde_json::from_value(entry).context("Invalid history entry"))
            .transpose()
    }

    /// The history entry that records conversation `key`'s agent as exited.
    fn exit_entry(&mut self, key: &str) -> Result<Option<Value>> {
        let mut listed = self.call("list_history", json!({"conversation_key": key}))?;
        Ok(listed["entries"]
            .as_array_mut()
            .and_then(|entries| {
                entries
                    .iter_mut()
                    .find(|entry| entry["conversation_key"] == key && entry["exited"] == true)
            })
            .map(Value::take))
    }

    /// Closes the topic of an agent no longer listed, once every reply it wrote
    /// is sent; false while one is not.
    pub(super) fn archive(&mut self, index: usize) -> Result<bool> {
        if self.elsewhere(index) {
            return Ok(false);
        }
        let key = self.state.topics[index].conversation_key.clone();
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
        // Its history says first: a worker or sandbox that can't be asked proves
        // no exit, so what the chat shows and its open cards stay as they are.
        let exited = if self.state.topics[index].closed {
            None
        } else {
            self.exited_agent(index)?
        };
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
        // Any other answer than that nothing has it starts the wait anew.
        let absent = self.absent.remove(&key);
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

/// `process`, a process key, in the form its conversation's key `key` has:
/// wrapped with the worker that one names, or plain.
pub(super) fn same_form(process: &str, key: &str) -> String {
    let own = vendetta_protocol::worker_identity(process).map_or(process, |(_, own)| own);
    let worker = vendetta_protocol::worker_identity(key).map(|(worker, _)| worker);
    fleet_form(own, worker)
}

/// `key` as every endpoint of the fleet names it: wrapped with `worker`, the
/// worker it was this endpoint's own on, when it names none.
pub(crate) fn fleet_form(key: &str, worker: Option<&str>) -> String {
    match worker {
        Some(worker) if vendetta_protocol::worker_identity(key).is_none() => {
            vendetta_protocol::worker_key(worker, key).unwrap_or_else(|| key.to_owned())
        }
        _ => key.to_owned(),
    }
}
