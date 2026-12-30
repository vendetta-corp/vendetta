//! Router tick orchestration, input dispatch, turn interrupts, and topic reconciliation.

use super::*;

impl Router {
    pub(crate) fn tick(&mut self) -> Result<()> {
        crate::trace::begin();
        // What changed between ticks, as a configuration did, is written first.
        let ticked = self.commit().and_then(|()| self.tick_traced());
        // Every change the tick made is written, also when it failed partway.
        let committed = self.commit();
        crate::trace::end();
        ticked.and(committed)
    }

    fn tick_traced(&mut self) -> Result<()> {
        self.active()?;
        // Nothing a send left set outlives its tick, whatever transport sends.
        self.transport.unrecorded().new_tick();
        self.transport.unrecorded().set_quiet(false);
        self.transport.unrecorded().set_routine(false);
        self.settle_earlier_deliveries()?;
        self.apply_events();
        crate::trace::phase("events");
        self.deliver_alerts();
        self.deliver_secrets();
        self.deliver_live();
        self.deliver_overview();
        self.deliver_notes();
        self.deliver_person_notes();
        self.deliver_receipts();
        self.hear();
        crate::trace::phase("deliveries");
        // What keeps messaging blocked this tick, each source with its first error: the
        // tick's error names them, never a message's content.
        let mut blocked: Vec<String> = Vec::new();
        let say =
            |source: &str, error: &anyhow::Error| format!("{source}: {}", crate::diagnostic(error));
        if let Err(error) = self.poll_sending() {
            blocked.push(say("sending", &error));
        }
        self.expire_pending_deliveries(chrono::Utc::now().timestamp_millis())?;
        self.expire_fences()?;
        crate::trace::phase("expiry");
        match self.expire_session_menu() {
            Ok(Some(destination)) => {
                if let Err(error) = self.notice(&destination, "Session selection timed out and was cancelled. Nothing was launched or submitted. Send a new message to start again.") {
                    blocked.push(say("session cleanup", &error));
                }
            }
            Ok(None) => {}
            Err(error) => blocked.push(say("session cleanup", &error)),
        }
        if let Err(error) = self.session_menu_again() {
            blocked.push(say("session menu", &error));
        }
        self.consume_local_deletions()?;
        self.end_shares()?;
        if Instant::now() >= self.next_media_cleanup {
            self.next_media_cleanup = Instant::now() + Duration::from_secs(60);
            if let Err(error) = self.media.cleanup() {
                blocked.push(say("media cleanup", &error));
            }
        }
        let discovery = self.discover_observed();
        crate::trace::phase("discovery");
        if let Ok(agents) = &discovery {
            self.settle_interrupts(agents)?;
        }
        if let Err(error) = &discovery {
            blocked.push(say("discovery", error));
        }
        if let Ok(agents) = &discovery {
            if let Err(error) = self.reconcile(agents) {
                blocked.push(say("reconcile", &error));
            }
            crate::trace::phase("reconcile");
            self.sync_chats(agents);
            self.drop_closed_asks()?;
            if let Err(error) = self.drop_deleted() {
                blocked.push(say("chats deleted elsewhere", &error));
            }
            self.transport.unrecorded().agents_listed(agents);
            crate::trace::phase("sync_chats");
            self.tell_opened();
            self.looked = true;
        }
        // An uncertain operation holds back only its own chat, never the others.
        self.say_unconfirmed();
        self.active()?;
        // Claim metadata has no prompt. After interruption, explain instead of replaying it.
        if let Some(claim) = &self.state.update {
            let destination = claim.destination.clone();
            let _ = self.notice(&destination, "A previous owner update was interrupted. It will not be replayed. Inspect this conversation and the agent terminal before retrying; a marked mutation may already have happened.");
            blocked.push("an interrupted owner update".into());
            self.state.update = None;
            self.save()?;
        }
        self.settle_owed()?;
        self.recover_spoken()?;
        self.recover_held_inputs()?;
        if let Ok(agents) = &discovery
            && let Err(error) = self.settle_exits(agents)
        {
            blocked.push(say("a stop", &error));
        }
        if let Ok(agents) = &discovery
            && let Err(error) = self.settle_stops(agents)
        {
            blocked.push(say("a stop elsewhere", &error));
        }
        crate::trace::phase("recover");
        self.active()?;
        // A send that failed once heard was settled and told; the tick reports it.
        if let Err(error) = self.poll_spoken() {
            blocked.push(say("spoken", &error));
        }
        self.active()?;
        let destinations: Vec<_> = self
            .state
            .topics
            .iter()
            .filter(|topic| !topic.deleted)
            .filter_map(|topic| topic.destination.clone())
            .collect();
        // What the poll's offset says was consumed is written before it.
        self.commit()?;
        let owed = self.owed_sequences();
        self.transport.unrecorded().keep(&owed);
        let mut updates = self
            .transport
            .unrecorded()
            .poll(self.state.offset, &destinations, &self.state.history)
            .map_err(|_| anyhow::anyhow!("Messaging update poll failed"))?;
        updates.sort_by_key(|update| update.sequence);
        // A bounded batch must not let a still-queued owner prompt lose to expiry.
        let input_backlog = updates.len() >= UPDATES_PER_TICK;
        let mut taken_back = self.taken_back(&updates);
        for (place, update) in updates.iter().enumerate().take(UPDATES_PER_TICK) {
            self.refused = None;
            self.active()?;
            if update.sequence < 0
                || self
                    .state
                    .offset
                    .is_some_and(|offset| update.sequence < offset)
            {
                continue;
            }
            let next = update
                .sequence
                .checked_add(1)
                .context("Messaging update sequence exhausted")?;
            let before = self.before(update);
            if let Some(cursor) = &update.history {
                ensure!(
                    cursor.destination == update.destination,
                    "History receipt destination mismatch"
                );
                if !self.record_history(cursor)? {
                    self.state.offset = Some(next);
                    self.save()?;
                    continue;
                }
            }
            self.state.offset = Some(next);
            let owned_update = self.owned(update);
            let display_only = update
                .callback
                .as_ref()
                .is_some_and(|callback| callback.data.starts_with("d:"));
            if let Some(said) = taken_back.remove(&update.sequence) {
                if let Err(error) = self.take_back(update, said) {
                    blocked.push(say("an update", &error));
                }
                continue;
            }
            if owned_update && !display_only {
                self.touch_idle_destination(&update.destination);
                self.asked_by_owner(&update.destination);
                self.state.update = Some(UpdateClaim {
                    sequence: update.sequence,
                    destination: update.destination.clone(),
                });
            }
            if owned_update {
                if !self.was_left(update) {
                    delivery_event(DeliveryEvent::Received, update, None);
                }
                self.owe(update);
                if self.wait_behind_owed(update)? {
                    self.taken(update);
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
            }
            // Album identity/deferred receipts and the consumed offset must
            // enter the same checkpoint; a crash must not expose partial siblings.
            let collected = if owned_update {
                self.collect_album(update)
            } else {
                Ok(false)
            };
            let handled = match collected {
                Ok(true) => {
                    self.taken(update);
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
                Ok(false) => {
                    self.save()?;
                    if !owned_update {
                        continue;
                    }
                    self.handle(update)
                }
                Err(error) if unlisted::untaken(&error) => Err(error),
                Err(error) => return Err(error),
            };
            // What came after it waits too: nothing overtakes it.
            if let Err(error) = &handled
                && unlisted::untaken(error)
            {
                self.leave(update, before, error, &updates[place + 1..])?;
                blocked.push(say("an update", error));
                break;
            }
            self.taken(update);
            if let Err(error) = handled {
                delivery_event(DeliveryEvent::HandlerFailed, update, Some(&error));
                self.active()?;
                if self.release_known(update, &error)? {
                    self.state.update = None;
                    self.save()?;
                    continue;
                }
                if !blocked.iter().any(|reason| reason.starts_with("an update")) {
                    blocked.push(say("an update", &error));
                }
                // A separate notice intent never replaces an unresolved topic mutation.
                if !self.state.topics.iter().any(|topic| {
                    topic.deleted && topic.destination.as_ref() == Some(&update.destination)
                }) {
                    let _ = self.notice(&update.destination, "This update could not be completed and will not be replayed. If input, interrupt, shutdown, topic deletion, or delivery was attempted, its outcome may be uncertain. Inspect the agent terminal before retrying; unresolved topics remain blocked.");
                }
            } else {
                delivery_event(DeliveryEvent::Handled, update, None);
            }
            self.active()?;
            self.state.update = None;
            self.save()?;
        }
        self.refused = None;
        self.finish_albums()?;
        self.refused = None;
        self.retry_stops()?;
        self.retry_held_prompts()?;
        self.refused = None;
        // Delivery failures are conversation-local. Only incomplete global input
        // or discovery prevents a sweep; each target retains its own safety guards.
        if !input_backlog && discovery.is_ok() {
            self.check_idle_timeouts()?;
        } else {
            self.forget_idle_observations()?;
            self.confirm_idle_exits()?;
        }
        // Display operations never preempt input or final delivery, and their
        // uncertainty is independent of agent mutation checkpoints.
        if self.transport.status_root().is_some() {
            let observed = self.discover_observed();
            let _ = self.sync_status(observed.as_deref().ok());
            self.active()?;
        }
        ensure!(
            blocked.is_empty(),
            "Messaging reconciliation or owner update failed ({}); retained intents and cursors were not replayed",
            blocked.join("; ")
        );
        Ok(())
    }

    pub(super) fn interrupt(&mut self, index: usize, sequence: i64, agent: &Agent) -> Result<()> {
        self.interrupt_turn(index, sequence, agent, None)
    }

    /// Ends `agent`'s running turn. `held` (Send now, its prompt): only while
    /// that prompt still waits; one the turn already took leaves it running,
    /// refused as `taken`, as one still held in a turn that took an earlier
    /// one is, as `after_turn`. The error of a refused one is the worker's
    /// `InputBlockReason`: nothing was sent.
    pub(super) fn interrupt_turn(
        &mut self,
        index: usize,
        sequence: i64,
        agent: &Agent,
        held: Option<&str>,
    ) -> Result<()> {
        let in_flight_input = matches!(
            self.state.topics[index].pending,
            Some(Pending::Input { sequence: earlier }) if self.sending_pending_sequence(earlier)
        )
        .then(|| match self.state.topics[index].pending {
            Some(Pending::Input { sequence: earlier }) => earlier,
            _ => unreachable!(),
        });
        self.state.topics[index].pending = Some(Pending::Interrupt { sequence });
        self.save()?;
        let mut args = json!({"id": agent.id});
        if let Some(prompt) = held {
            args["held"] = json!(prompt);
        }
        let receipt = self.call("interrupt_agent", args)?;
        ensure!(
            receipt["id"] == agent.id
                && (receipt["interrupt_sent"] == true || receipt["rejected"] == true),
            "Invalid agent interrupt receipt; outcome is uncertain"
        );
        // A refused interrupt sent nothing, so it settles too; keep any
        // still-running off-thread send recorded until `poll_sending` settles it.
        self.state.topics[index].pending =
            in_flight_input.map(|sequence| Pending::Input { sequence });
        self.save()?;
        if receipt["interrupt_sent"] != true {
            return Err(
                serde_json::from_value::<vendetta_protocol::InputBlockReason>(
                    receipt["reason"].clone(),
                )
                .unwrap_or(vendetta_protocol::InputBlockReason::Unavailable)
                .into(),
            );
        }
        Ok(())
    }

    pub(crate) fn handle(&mut self, update: &Incoming) -> Result<()> {
        if update.authorized {
            self.owner_here(&update.destination);
        }
        // Stopped from elsewhere since the tick began: what waited goes first,
        // so this does not wait behind it and go with it.
        if let Some(key) = self.waiting_at(&update.destination) {
            self.end_waiting(&key)?;
        }
        // Input to a chat whose marked send is being transcribed or whose
        // previous send is still confirming waits behind it.
        if self.hold_behind_spoken(update)? || self.hold_behind_sending(update)? {
            return Ok(());
        }
        if self.session_update(update)? {
            return Ok(());
        }
        self.handle_input(update, None)
    }

    pub(super) fn handle_input(
        &mut self,
        update: &Incoming,
        initial: Option<&Agent>,
    ) -> Result<()> {
        // Every way into a chat waits behind its marked send being transcribed.
        if self.hold_behind_spoken(update)? {
            return Ok(());
        }
        let Some(()) = self.input_callback(update)? else {
            return Ok(());
        };
        let Some(command) = self.input_command(update, initial)? else {
            return Ok(());
        };
        let Some(target) = self.input_target(update, initial, &command)? else {
            return Ok(());
        };
        let Some(current) = self.input_agent(update, initial, &command, &target)? else {
            return Ok(());
        };
        self.submit_input(update, initial, &command, &target, current)
    }

    fn reconcile(&mut self, agents: &[Agent]) -> Result<()> {
        self.complete_session_launches(agents)?;
        // Serialize new bindings against a confirmed deletion's exact topic
        // snapshot and durable authority write. A topic cannot appear in that
        // gap, nor can an exiting agent's topic be archived as an ordinary
        // exit. Routers share the lock; the deletion takes it alone.
        let missed = self.find_missed();
        let _creation_lock = if self.bindings_due(agents) || self.opens_missed() {
            let directory = self
                .store
                .path
                .parent()
                .context("Missing messaging directory")?;
            let lock = File::open(directory)?;
            lock.lock_shared()?;
            self.local_deletions = reset::withheld(&self.deletions()?);
            self.bindings_checked();
            Some(lock)
        } else {
            None
        };
        let master = self.master(agents).cloned();
        if let Some(master) = &master {
            self.last_master = Some(master.conversation_key.clone());
        }
        let master = master.map(|agent| agent.id);
        self.note_left(agents);
        self.unknown_since
            .retain(|key, _| agents.iter().any(|agent| &agent.process_key == key));
        self.unheard
            .retain(|_, asked| asked.elapsed() < chats::UNHEARD_RECHECK);
        self.unwritten_since
            .retain(|key, _| agents.iter().any(|agent| &agent.conversation_key == key));
        self.answered_approvals
            .retain(|key| agents.iter().any(|agent| &agent.process_key == key));
        let mut failed = false;
        if let Err(error) = self.settle_unnamed(agents) {
            eprintln!("Chats without a computer: {error:#}");
            failed = true;
        }
        for index in 0..self.state.topics.len() {
            if matches!(
                self.state.topics[index].pending,
                Some(Pending::ConversationReset { .. })
            ) && self.complete_conversation_reset(index, agents).is_err()
            {
                failed = true;
            }
        }
        // Creation and final draining both get bounded round-robin work.
        for step in 0..agents.len().min(TOPICS_PER_TICK) {
            let agent = &agents[(self.next_agent + step) % agents.len()];
            self.active()?;
            if !unique(agents, agent)
                || self.deletion_names(&agent.conversation_key)
                || self.awaits_name(agent)
            {
                continue;
            }
            let key = agent.conversation_key.clone();
            let is_master = master.as_deref() == Some(&agent.id);
            match self.reading(agent, |router| router.adopt(agent, is_master)) {
                Ok(_) => self.trouble(&key, None),
                Err(error) => {
                    self.trouble(&key, Some(&error));
                    self.state.idle_observations.remove(&key);
                }
            }
        }
        if !agents.is_empty() {
            self.next_agent = (self.next_agent + TOPICS_PER_TICK) % agents.len();
        }
        self.open_missed(missed)?;
        self.regroup_chats(agents)?;
        self.arrange_places(agents)?;
        self.offer_initial_sessions(agents)?;
        let count = self.state.topics.len();
        // Chats whose agents wrote to their transcripts come first, so a reply
        // reaches the owner at the next tick, not after a round of every chat,
        // and never after the alert about it.
        self.keep_written(
            &agents
                .iter()
                .map(|agent| agent.process_key.as_str())
                .collect(),
        );
        let order: Vec<usize> = (0..count)
            .map(|step| (self.next_topic + step) % count)
            .filter(|&index| {
                let topic = &self.state.topics[index];
                !topic.deleted && !topic.superseded
            })
            .collect();
        let mut fresh: Vec<usize> = order
            .iter()
            .copied()
            .filter(|&index| {
                agents.iter().any(|agent| {
                    agent.conversation_key == self.state.topics[index].conversation_key
                        && self.wrote(&agent.process_key)
                })
            })
            .take(TOPICS_PER_TICK)
            .collect();
        let renamed = self.renamed_topics(agents, &order, &fresh);
        fresh.extend(renamed);
        // So does one whose agent exited, as after a Stop.
        let exited = self.exited_topics(&order, &fresh);
        fresh.extend(exited);
        // So do chats whose agent's state changed: a question, an approval,
        // or a turn's end shows at once, not after a round of every chat.
        let changed = self.changed_topics(agents, &order, &fresh);
        fresh.extend(changed);
        let rotation: Vec<usize> = (0..count.min(TOPICS_PER_TICK))
            .map(|step| (self.next_topic + step) % count)
            .filter(|index| !fresh.contains(index))
            .collect();
        for index in fresh.into_iter().chain(rotation) {
            self.active()?;
            if self.state.topics[index].pending.is_some()
                || self.state.topics[index].superseded
                || self.state.topics[index].deleted
                || self.deletion_asked(index)
            {
                continue;
            }
            let key = &self.state.topics[index].conversation_key;
            let matches: Vec<_> = agents
                .iter()
                .filter(|agent| &agent.conversation_key == key)
                .collect();
            let result = if let [agent] = matches.as_slice() {
                if unique(agents, agent) {
                    let is_master = master.as_deref() == Some(&agent.id);
                    let synced =
                        self.reading(agent, |router| router.sync_topic(index, agent, is_master));
                    if synced.is_ok() {
                        self.synced(&agent.process_key);
                    }
                    synced
                } else {
                    self.rename_topic(index, inactive_topic_name(&self.state.topics[index], "○"))
                }
            } else if !matches.is_empty()
                || agents
                    .iter()
                    .any(|agent| agent.process_key == self.state.topics[index].process_key)
            {
                self.rename_topic(index, inactive_topic_name(&self.state.topics[index], "○"))
            } else if self.unheard.contains_key(key) {
                continue;
            } else {
                self.archive(index).map(|_| ())
            };
            let key = self.state.topics[index].conversation_key.clone();
            match &result {
                // A sandbox that cannot answer now is waited for: nothing
                // reached it, and the topic is reconciled once it can.
                Err(error) if sandboxes::refused(error).is_some() => {}
                Err(error) => {
                    self.trouble(&key, Some(error));
                    self.state.idle_observations.remove(&key);
                }
                Ok(_) => self.trouble(&key, None),
            }
        }
        if count > 0 {
            self.next_topic = (self.next_topic + TOPICS_PER_TICK) % count;
        }
        // Each conversation's failure stays its own (`troubled`, said in the log); only a
        // reset that could not finish, which holds the whole chat list, fails the tick.
        ensure!(!failed, "A conversation reset could not finish");
        Ok(())
    }

    /// A conversation that could not reconcile, or reconciled again: said once per reason,
    /// by the conversation's short hash and the error, never a message's content.
    /// Topics whose uncertain operation keeps messaging from saying it is
    /// available. An unconfirmed reply holds back only its own chat, whose
    /// card says so; it settles on its own (`delivery_timeout.rs`).
    fn say_unconfirmed(&mut self) {
        let now: HashSet<(String, &'static str)> = self
            .state
            .topics
            .iter()
            .filter(|topic| !self.remakes(topic))
            .filter_map(|topic| {
                let pending = topic.pending.as_ref()?;
                Some((topic.conversation_key.clone(), fence_expiry::label(pending)))
            })
            .collect();
        let platform = self.transport.platform();
        for (key, label) in now.difference(&self.unconfirmed) {
            let hash = vendetta_protocol::reference::key_hash(key);
            eprintln!(
                "{platform} messaging: conversation {hash} holds an unconfirmed {label}, never repeated; only its chat waits"
            );
        }
        for (key, label) in self.unconfirmed.difference(&now) {
            let hash = vendetta_protocol::reference::key_hash(key);
            eprintln!("{platform} messaging: conversation {hash}'s unconfirmed {label} settled");
        }
        self.unconfirmed = now;
    }

    pub(crate) fn trouble(&mut self, key: &str, error: Option<&anyhow::Error>) {
        let hash = vendetta_protocol::reference::key_hash(key);
        let platform = self.transport.platform();
        match error {
            Some(error) => {
                let said = crate::diagnostic(error);
                if self.troubled.get(key) != Some(&said) {
                    eprintln!(
                        "{platform} messaging: conversation {hash} could not reconcile ({said}); the others go on"
                    );
                    self.troubled.insert(key.to_owned(), said);
                }
            }
            // A tick that did not read its replies proves nothing while a read is failing.
            None if self.unread.contains(key) => {}
            None => {
                if self.troubled.remove(key).is_some() {
                    eprintln!("{platform} messaging: conversation {hash} reconciles again");
                }
            }
        }
    }
}
