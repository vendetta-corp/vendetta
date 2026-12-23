//! The status cards and the control dashboard: their entries, receipts, and buttons.

use super::*;

impl Router {
    pub(super) fn dashboard_callback(&mut self, update: &Incoming) -> Result<()> {
        self.active()?;
        ensure!(
            update.authorized
                && self.transport.status_root().as_ref() == Some(&update.destination)
                && update.text.is_none()
                && update.photo.is_none()
                && update.document.is_none()
                && update.reply_document.is_none()
                && update.voice.is_none()
                && update.reply_to.is_none()
                && update.reply_photo.is_none()
                && update.reply_voice.is_none()
                && update.reply_text.is_none(),
            "Dashboard controls require the authorized control channel"
        );
        let callback = update
            .callback
            .as_ref()
            .context("Missing dashboard control")?;
        let drawing = self
            .transport
            .status_drawing()
            .context("Missing status drawing")?;
        ensure!(
            self.state.dashboard.iter().any(|page| {
                page.destination == update.destination
                    && page.receipt.message_id.as_deref() == Some(callback.message_id.as_str())
            }) || self.transport.is_private_view(&callback.id),
            "Dashboard control is stale"
        );
        let action = drawing
            .action(&callback.data)
            .context("Invalid dashboard control")?;
        let agents = self.discover().ok();
        let entries: Vec<_> = self
            .status_entries(agents.as_deref())?
            .into_iter()
            .map(|(_, entry)| entry)
            .collect();
        let health = self.dashboard_health(agents.is_some());
        let rendered = match action {
            crate::DashboardAction::Refresh => {
                for cache in self.status_cache.values_mut() {
                    cache.fingerprint.clear();
                    cache.next_read = Instant::now();
                }
                drawing.view(&entries, &health, "all", 0)
            }
            crate::DashboardAction::View { filter, page } => {
                drawing.view(&entries, &health, &filter, page)
            }
        };
        self.active()?;
        self.effect()?.answer_view(&callback.id, &rendered)
    }

    pub(crate) fn status_callback(&mut self, update: &Incoming) -> Result<()> {
        self.active()?;
        ensure!(
            update.authorized && self.transport.status_root().is_some(),
            "Unauthorized status control"
        );
        let callback = update
            .callback
            .as_ref()
            .context("Missing status callback")?;
        let mut fields = callback.data.split(':');
        ensure!(fields.next() == Some("s"), "Invalid status control");
        let token = fields.next().context("Missing control token")?;
        let action = fields.next().context("Missing control action")?;
        ensure!(
            fields.next().is_none() && matches!(action, "refresh" | "stop"),
            "Invalid control action"
        );
        let index = self
            .state
            .topics
            .iter()
            .position(|topic| {
                topic.destination.as_ref() == Some(&update.destination)
                    && topic
                        .card
                        .as_ref()
                        .and_then(|card| card.message_id.as_deref())
                        == Some(callback.message_id.as_str())
                    && topic.control.as_ref().is_some_and(|control| {
                        control.token == token && control.process_key == topic.process_key
                    })
            })
            .context("Stale status card")?;
        let topic = &self.state.topics[index];
        ensure!(!topic.deleted, "Deleted status card");
        if action == "refresh" {
            // This only requests display observation. Blocked, exited, and
            // approval states must remain inspectable without agent control.
            self.status_cache.remove(&format!("card:{index}"));
            self.next_card = index;
            self.callback_notice(update, "Refreshing observed status; no input was sent.");
            return Ok(());
        }
        ensure!(
            !topic.superseded
                // A new press supersedes an uncertain interrupt; its own replay never repeats it.
                && match topic.pending {
                    None => true,
                    Some(Pending::Interrupt { sequence }) => sequence != update.sequence,
                    Some(_) => false,
                }
                && !topic.question_pending
                && !self.notice_pending(&update.destination),
            "Status control is blocked"
        );
        let key = topic.conversation_key.clone();
        let process = topic.process_key.clone();
        let agent = self.target(&key, false)?;
        ensure!(
            agent.process_key == process
                && !agent.question_pending
                && !matches!(agent.state, AgentState::Approval | AgentState::Unknown),
            "Status identity or state changed"
        );
        ensure!(
            !self.sync_question(index, &agent, false)?,
            "Question is pending"
        );
        let current = self.target(&key, false)?;
        ensure!(
            current.id == agent.id
                && current.process_key == process
                && !current.question_pending
                && !matches!(current.state, AgentState::Approval | AgentState::Unknown)
                && !self.sync_question(index, &current, false)?,
            "Status identity or state changed"
        );
        ensure!(current.state == AgentState::Running, "Agent is not running");
        match self.interrupt(index, update.sequence, &current) {
            Ok(()) => self.callback_notice(update, "Interrupt sent; no prompt was approved."),
            Err(error) => match error.downcast_ref().copied() {
                Some(why) => self.callback_refusal(update, &not_interrupted(why)),
                None => return Err(error),
            },
        }
        self.status_cache.remove(&format!("card:{index}"));
        self.next_card = index;
        Ok(())
    }

    pub(super) fn status_due(&self, key: &str, checksum: &str) -> bool {
        self.status_cache.get(key).is_none_or(|cache| {
            Instant::now() >= cache.retry_after
                && (cache.fingerprint != checksum || Instant::now() >= cache.next_read)
        })
    }

    pub(super) fn sync_status_message(
        &mut self,
        dashboard: bool,
        index: usize,
        destination: &Destination,
        rendered: &crate::Rendered,
        checksum: String,
    ) -> Result<()> {
        self.active()?;
        let key = format!("{}:{index}", if dashboard { "dashboard" } else { "card" });
        let mut receipt = if dashboard {
            self.state.dashboard[index].receipt.clone()
        } else {
            self.state.topics[index].card.clone().unwrap_or_default()
        };
        let result = (|| -> Result<()> {
            if let Some(after) = receipt.retry_after_ms {
                let now = i64::try_from(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)?
                        .as_millis(),
                )?;
                ensure!(
                    after != i64::MAX && now >= after,
                    "Status creation cooldown is active"
                );
            }
            if let Some(id) = &receipt.message_id {
                if self.effect()?.reconcile_status(destination, id, rendered)? {
                    return Ok(());
                }
                // Only a confirmed missing message clears its exact receipt.
                receipt = StatusReceipt::default();
            }
            ensure!(!receipt.creating, "Status creation outcome is uncertain");
            receipt.creating = true;
            receipt.retry_after_ms = None;
            self.set_status_receipt(dashboard, index, receipt.clone());
            self.save()?;
            self.active()?;
            let id = match self.effect()?.create_status(destination, rendered) {
                Ok(crate::StatusCreateOutcome::Created(id)) => id,
                Ok(crate::StatusCreateOutcome::Uncertain) => {
                    bail!("Status creation outcome is uncertain");
                }
                Ok(crate::StatusCreateOutcome::Deferred(delay)) => {
                    self.defer_status_creation(dashboard, index, receipt, delay)?;
                    bail!("Status creation deferred");
                }
                Err(error) => {
                    // The transport guarantees that no POST was dispatched.
                    self.defer_status_creation(dashboard, index, receipt, Duration::from_secs(3))?;
                    return Err(error);
                }
            };
            ensure!(bounded(&id, 256), "Invalid status creation receipt");
            receipt.message_id = Some(id.clone());
            receipt.creating = false;
            self.set_status_receipt(dashboard, index, receipt);
            self.save()?;
            self.active()?;
            ensure!(
                self.effect()?
                    .reconcile_status(destination, &id, rendered)?,
                "Created status disappeared"
            );
            Ok(())
        })();
        let now = Instant::now();
        self.status_cache.insert(
            key,
            StatusCache {
                fingerprint: if result.is_ok() {
                    checksum
                } else {
                    String::new()
                },
                next_read: now + Duration::from_secs(30),
                retry_after: now + Duration::from_secs(3),
            },
        );
        result
    }

    pub(super) fn defer_status_creation(
        &mut self,
        dashboard: bool,
        index: usize,
        mut receipt: StatusReceipt,
        delay: Duration,
    ) -> Result<()> {
        // Anchor to response receipt time, round up, and freeze on overflow.
        // Persist the entire server deadline so restart cannot shorten it.
        receipt.retry_after_ms = Some(
            std::time::SystemTime::now()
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
                .unwrap_or(i64::MAX),
        );
        receipt.creating = false;
        self.set_status_receipt(dashboard, index, receipt);
        self.save()
    }

    pub(super) fn set_status_receipt(
        &mut self,
        dashboard: bool,
        index: usize,
        receipt: StatusReceipt,
    ) {
        if dashboard {
            self.state.dashboard[index].receipt = receipt;
        } else {
            self.state.topics[index].card = Some(receipt);
        }
    }

    pub(super) fn status_entries(
        &mut self,
        agents: Option<&[Agent]>,
    ) -> Result<Vec<(usize, crate::StatusEntry)>> {
        use crate::{StatusEntry, StatusKind};
        self.active()?;
        if agents.is_some()
            && let Some(now) = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|time| i64::try_from(time.as_millis()).ok())
        {
            self.last_status_observed_ms = now - now.rem_euclid(60_000);
        }
        let mut entries = Vec::new();
        let mut managers = Vec::new();
        let mut changed = false;
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            if topic.deleted || topic.destination.is_none() {
                continue;
            }
            let destination = topic.destination.clone().unwrap();
            let observed = agents.and_then(|agents| {
                agents.iter().find(|agent| {
                    agent.conversation_key == topic.conversation_key
                        && agent.provider == topic.provider
                        && agent.process_key == topic.process_key
                        && unique(agents, agent)
                })
            });
            let uncertain =
                topic.pending.is_some() || topic.superseded || self.notice_pending(&destination);
            let project = destination
                .group
                .as_deref()
                .and_then(|id| {
                    self.state
                        .projects
                        .iter()
                        .find(|group| group.id.as_deref() == Some(id))
                })
                .map(|group| group.shown())
                .or_else(|| observed.map(|agent| agent.project.as_str()));
            let topic = &mut self.state.topics[index];
            if let Some(project) = project
                && !topic.project.chars().eq(project.chars().take(2048))
            {
                topic.project = project.chars().take(2048).collect();
                changed = true;
            }
            if let Some(agent) = observed {
                if !topic.title.chars().eq(agent.title.chars().take(2048)) {
                    topic.title = agent.title.chars().take(2048).collect();
                    changed = true;
                }
                if topic
                    .control
                    .as_ref()
                    .is_none_or(|control| control.process_key != agent.process_key)
                {
                    let mut bytes = [0; 16];
                    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
                    topic.control = Some(StatusControl {
                        process_key: agent.process_key.clone(),
                        token: bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
                    });
                    changed = true;
                }
            }
            let kind = if uncertain {
                StatusKind::Blocked
            } else if let Some(agent) = observed {
                if agent.state == AgentState::Approval {
                    StatusKind::Approval
                } else if agent.question_pending || topic.question_pending {
                    StatusKind::Question
                } else {
                    match agent.state {
                        AgentState::Running => StatusKind::Running,
                        AgentState::Idle | AgentState::Input if agent.team_working => {
                            StatusKind::TeamWorking
                        }
                        AgentState::Idle | AgentState::Input => StatusKind::Ready,
                        _ => StatusKind::Unknown,
                    }
                }
            } else if agents.is_some_and(|agents| {
                !agents.iter().any(|agent| {
                    agent.conversation_key == topic.conversation_key
                        || agent.process_key == topic.process_key
                })
            }) {
                StatusKind::Exited
            } else {
                StatusKind::Unknown
            };
            let detail = if topic.superseded {
                Some(
                    "Conversation identity changed. Input remains paused until the exact agent is verified.",
                )
            } else if let Some(pending) = &topic.pending {
                Some(match pending {
                    Pending::Input { .. } => {
                        "The last message's delivery is unconfirmed and won't be resent."
                    }
                    Pending::Resume { .. } => {
                        "Resume is unconfirmed; it will not be retried. Inspect the terminal. A new prompt can use the exact conversation once it is live."
                    }
                    Pending::ConversationReset { .. } => {
                        "Conversation reset is unconfirmed and will not be resent. This topic stays pinned until the exact process exposes its new conversation."
                    }
                    Pending::Interrupt { .. } => {
                        "An interrupt is unconfirmed. It will not be repeated automatically."
                    }
                    Pending::Terminate { delete: true, .. } => {
                        "The agent is still stopping. This channel is deleted once it has exited."
                    }
                    Pending::Terminate { .. } => {
                        "The agent is still stopping. Messages sent here meanwhile wait."
                    }
                    Pending::DeleteTopic { .. } => {
                        "Channel deletion is unconfirmed. No automatic retry is allowed."
                    }
                    Pending::Reply { .. } => {
                        "A reply delivery is unconfirmed. It will not be repeated automatically."
                    }
                    Pending::Create => {
                        "Channel creation is unconfirmed. No duplicate channel will be created."
                    }
                    Pending::Close | Pending::Reopen | Pending::Notice | Pending::Blocked => {
                        "A previous operation is unresolved. Input remains paused."
                    }
                })
            } else {
                match kind {
                    StatusKind::Approval => Some(
                        "Review the approval in the agent terminal. Discord cannot approve or bypass it.",
                    ),
                    StatusKind::Question if topic.question_id.is_some() => {
                        Some("Open the conversation to answer the current question.")
                    }
                    StatusKind::Question => Some(
                        "Answer in the agent terminal; no native question menu is currently available here.",
                    ),
                    StatusKind::Blocked => Some(
                        "A notice delivery is unconfirmed. It will not be repeated automatically.",
                    ),
                    StatusKind::Unknown => Some(
                        "The agent state could not be verified. Refresh checks status without sending input.",
                    ),
                    _ => None,
                }
            };
            let controls = observed.filter(|agent| {
                !uncertain
                    && !agent.question_pending
                    && !topic.question_pending
                    && !matches!(agent.state, AgentState::Approval | AgentState::Unknown)
            });
            entries.push((
                index,
                StatusEntry {
                    project: topic.project.clone(),
                    project_id: destination.group.clone(),
                    detail: detail.map(str::to_owned),
                    title: if topic.title.is_empty() {
                        topic.name.clone()
                    } else {
                        topic.title.clone()
                    },
                    provider: topic.provider.clone(),
                    kind,
                    updated_ms: observed
                        .map_or(topic.observed_ms.unwrap_or(0), |agent| agent.updated_ms),
                    channel_url: self
                        .transport
                        .status_link(&destination, None)
                        .context("Invalid status channel link")?,
                    latest_url: topic
                        .latest_reply
                        .as_deref()
                        .and_then(|id| self.transport.status_link(&destination, Some(id))),
                    control_token: topic
                        .control
                        .as_ref()
                        .filter(|control| control.process_key == topic.process_key)
                        .map(|control| control.token.clone()),
                    can_stop: controls.is_some_and(|agent| agent.state == AgentState::Running),
                    managed_by: None,
                },
            ));
            managers.push(
                observed
                    .map(|agent| agent.managers.clone())
                    .unwrap_or_default(),
            );
        }
        for ((index, entry), keys) in entries.iter_mut().zip(&managers) {
            entry.managed_by = self.managed_by(*index, keys, agents);
        }
        if changed {
            self.save()?;
        }
        Ok(entries)
    }

    /// The mark of a member none of whose managers (by their topics, any state)
    /// share its project: its oldest manager in another project.
    fn managed_by(
        &self,
        index: usize,
        keys: &[String],
        agents: Option<&[Agent]>,
    ) -> Option<crate::ManagedBy> {
        let project = &self.state.topics[index].project;
        let mut found = None;
        for key in keys {
            let Some(topic) = self.state.topics.iter().find(|topic| {
                !topic.deleted && topic.destination.is_some() && &topic.conversation_key == key
            }) else {
                continue;
            };
            if &topic.project == project {
                return None;
            }
            found.get_or_insert(topic);
        }
        let topic = found?;
        let live = agents.and_then(|agents| {
            agents
                .iter()
                .find(|agent| agent.conversation_key == topic.conversation_key)
        });
        let title = live
            .map(|agent| agent.title.as_str())
            .filter(|title| !title.is_empty())
            .or_else(|| (!topic.title.is_empty()).then_some(topic.title.as_str()))
            .unwrap_or(topic.name.as_str());
        Some(crate::ManagedBy {
            title: title.chars().take(2048).collect(),
            url: self
                .transport
                .status_link(topic.destination.as_ref().unwrap(), None),
        })
    }

    pub(super) fn dashboard_health(&self, available: bool) -> crate::DashboardHealth {
        crate::DashboardHealth {
            observed_ms: self.last_status_observed_ms,
            available,
        }
    }

    pub(crate) fn sync_status(&mut self, agents: Option<&[Agent]>) -> Result<()> {
        self.active()?;
        let root = self
            .transport
            .status_root()
            .context("Missing status root")?;
        let drawing = self
            .transport
            .status_drawing()
            .context("Missing status drawing")?;
        let entries = self.status_entries(agents)?;
        // Round-robin scan skips unchanged cards without issuing any network IO.
        let start = entries.partition_point(|(index, _)| *index < self.next_card);
        for step in 0..entries.len() {
            let (index, entry) = &entries[(start + step) % entries.len()];
            let index = *index;
            let rendered = drawing.card(entry);
            let checksum = fingerprint(std::slice::from_ref(&rendered), &[])?;
            if !self.status_due(&format!("card:{index}"), &checksum) {
                continue;
            }
            self.next_card = index + 1;
            let destination = self.state.topics[index].destination.clone().unwrap();
            let _ = self.sync_status_message(false, index, &destination, &rendered, checksum);
            self.active()?;
            break;
        }
        let entries: Vec<_> = entries.into_iter().map(|(_, entry)| entry).collect();
        let mut pages = drawing.dashboard(&entries, &self.dashboard_health(agents.is_some()));
        let first_url = self
            .state
            .dashboard
            .first()
            .and_then(|page| page.receipt.message_id.as_deref())
            .and_then(|id| self.transport.status_link(&root, Some(id)));
        while pages.len() < self.state.dashboard.len() {
            // Retain and clear old pages instead of deleting a remotely uncertain action.
            pages.push(drawing.inactive_dashboard(first_url.as_deref()));
        }
        while self.state.dashboard.len() < pages.len() {
            self.state.dashboard.push(DashboardPage {
                destination: root.clone(),
                receipt: StatusReceipt::default(),
            });
        }
        for step in 0..pages.len() {
            let index = (self.next_dashboard + step) % pages.len();
            ensure!(
                self.state.dashboard[index].destination == root,
                "Dashboard root changed"
            );
            let checksum = fingerprint(std::slice::from_ref(&pages[index]), &[])?;
            if !self.status_due(&format!("dashboard:{index}"), &checksum) {
                continue;
            }
            self.next_dashboard = index + 1;
            let _ = self.sync_status_message(true, index, &root, &pages[index], checksum);
            self.active()?;
            break;
        }
        Ok(())
    }
}
