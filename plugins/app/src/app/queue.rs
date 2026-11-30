//! Messages the owner queued for after the agent's turn, and handing the
//! next one to the router once the agent is idle.
use super::*;

/// Messages per chat queue.
pub(crate) const MAX_QUEUED: usize = 50;

/// How long an agent must stay idle before the next queued message goes,
/// so a message the owner just sent directly starts first.
#[cfg(not(test))]
pub(super) const QUEUE_SETTLE: Duration = Duration::from_secs(3);

#[cfg(test)]
pub(super) const QUEUE_SETTLE: Duration = Duration::ZERO;

/// A turn too quick to be seen running ends the flight once the agent is
/// not running this long after the message went.
#[cfg(not(test))]
pub(super) const QUEUE_FLIGHT_LIMIT: Duration = Duration::from_secs(20);

#[cfg(test)]
pub(super) const QUEUE_FLIGHT_LIMIT: Duration = Duration::from_millis(50);

impl State {
    #[cfg(test)]
    pub(crate) fn queue_json(&self, topic: &str) -> Value {
        wire::frame("queue", &self.queue(topic))
    }

    pub(crate) fn queue(&self, topic: &str) -> wire::Queue {
        wire::Queue {
            topic: topic.to_owned(),
            items: self
                .queues
                .get(topic)
                .into_iter()
                .flatten()
                .map(|item| wire::QueueItem {
                    id: item.id.to_string(),
                    text: item.text.clone(),
                })
                .collect(),
            sending: self
                .flights
                .get(topic)
                .map(|flight| flight.item.to_string()),
            paused: self.paused.contains(topic),
        }
    }

    pub(super) fn emit_queue(&mut self, topic: &str) {
        let event = wire::frame("queue", &self.queue(topic));
        self.emit(event);
    }

    /// One owner edit to a chat's queue: `add`, `edit`, `remove`, `move`,
    /// `resume`, or `clear`. Returns the added item's ID.
    pub(crate) fn edit_queue(
        &mut self,
        topic: &str,
        action: &str,
        id: Option<u64>,
        text: Option<&str>,
        index: Option<usize>,
    ) -> Result<Option<u64>> {
        ensure!(self.topic(topic).is_some(), "Unknown or deleted app topic");
        let valid = |text: Option<&str>| -> Result<String> {
            let text = text.context("Missing message text")?;
            ensure!(
                !text.trim().is_empty() && text.len() <= 64 * 1024 && !text.contains('\0'),
                "Invalid message text"
            );
            Ok(text.to_owned())
        };
        let mut added = None;
        let queue = self.queues.entry(topic.to_owned()).or_default();
        let position = |queue: &VecDeque<Queued>| {
            id.and_then(|id| queue.iter().position(|item| item.id == id))
                .context("That queued message was already sent or removed")
        };
        match action {
            "add" => {
                ensure!(queue.len() < MAX_QUEUED, "The queue is full");
                let text = valid(text)?;
                let next = self.persisted.last_id.max(1);
                self.persisted.last_id = next + 1;
                let queue = self.queues.get_mut(topic).expect("created above");
                queue.push_back(Queued { id: next, text });
                added = Some(next);
            }
            "edit" => {
                let index = position(queue)?;
                queue[index].text = valid(text)?;
            }
            "remove" => {
                let index = position(queue)?;
                queue.remove(index);
            }
            "move" => {
                let from = position(queue)?;
                let item = queue.remove(from).expect("found");
                let to = index.unwrap_or(0).min(queue.len());
                queue.insert(to, item);
            }
            "resume" => {
                self.paused.remove(topic);
            }
            "clear" => queue.clear(),
            _ => bail!("Unsupported queue action"),
        }
        if self.queues.get(topic).is_some_and(VecDeque::is_empty)
            && !self.flights.contains_key(topic)
        {
            self.queues.remove(topic);
            self.paused.remove(topic);
        }
        self.emit_queue(topic);
        Ok(added)
    }

    /// Notes a chat's agent state for queue dispatch.
    pub(super) fn observe_state(&mut self, topic: &str, state: TopicState) {
        // A manager whose team works has ended its own turn.
        if state.turn_ended() {
            self.idle_since
                .entry(topic.to_owned())
                .or_insert_with(Instant::now);
        } else {
            self.idle_since.remove(topic);
        }
        let Some(flight) = self.flights.get_mut(topic) else {
            return;
        };
        // The turn is over when the agent stops running, however it stops:
        // idle, a question, an approval, or an unknown state.
        if state == TopicState::Running {
            flight.ran = true;
        } else if flight.ran {
            self.flights.remove(topic);
            self.emit_queue(topic);
        }
    }

    /// The next queued message whose agent has finished its turn, taken off
    /// its queue and marked in flight.
    pub(super) fn next_queued(&mut self) -> Option<(String, Queued)> {
        let now = Instant::now();
        // Clear flights whose turn was too quick to observe.
        let stale: Vec<String> = self
            .flights
            .iter()
            .filter(|(topic, flight)| {
                !flight.ran
                    && now.duration_since(flight.dispatched) > QUEUE_FLIGHT_LIMIT
                    && self
                        .topic(topic)
                        .is_some_and(|meta| parse_name(&meta.name).0 != TopicState::Running)
            })
            .map(|(topic, _)| topic.clone())
            .collect();
        for topic in stale {
            self.flights.remove(&topic);
            self.emit_queue(&topic);
        }
        // After a restart no state change has been seen yet; read it from the name.
        let unseen: Vec<String> = self
            .queues
            .keys()
            .filter(|topic| !self.idle_since.contains_key(*topic))
            .filter(|topic| {
                self.topic(topic)
                    .is_some_and(|meta| parse_name(&meta.name).0.turn_ended())
            })
            .cloned()
            .collect();
        for topic in unseen {
            self.idle_since.insert(topic, now);
        }
        let pending: std::collections::HashSet<Option<String>> = self
            .incoming
            .iter()
            .filter_map(|update| self.topic_key_of(update))
            .collect();
        let topic = self
            .queues
            .iter()
            .filter(|(topic, queue)| {
                !queue.is_empty()
                    && !self.flights.contains_key(*topic)
                    && !self.paused.contains(*topic)
                    && !pending.contains(&Some((*topic).clone()))
                    && self
                        .idle_since
                        .get(*topic)
                        .is_some_and(|since| now.duration_since(*since) >= QUEUE_SETTLE)
            })
            .map(|(topic, _)| topic.clone())
            .next()?;
        let item = self.queues.get_mut(&topic)?.pop_front()?;
        self.flights.insert(
            topic.clone(),
            Flight {
                item: item.id,
                message: None,
                dispatched: now,
                ran: false,
            },
        );
        Some((topic, item))
    }
}

impl Hub {
    /// Hands the next queued message whose agent finished its turn to the
    /// router, as ordinary owner input. One that could not be submitted goes
    /// back to the front, and its queue stops until the owner resumes it.
    pub(crate) fn dispatch_queued(&self) {
        let Some((topic, item)) = self.lock().next_queued() else {
            return;
        };
        let result = self.submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: format!("queue-{}", item.id),
            device: None,
            topic: Some(topic.clone()),
            text: Some(item.text.clone()),
            reply_to: None,
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        });
        let mut state = self.lock();
        match result {
            Ok(id) => {
                if let Some(flight) = state.flights.get_mut(&topic) {
                    flight.message = Some(id);
                }
            }
            Err(_) => {
                state.flights.remove(&topic);
                state
                    .queues
                    .entry(topic.clone())
                    .or_default()
                    .push_front(item);
                state.paused.insert(topic.clone());
            }
        }
        state.emit_queue(&topic);
        drop(state);
        self.changed.notify_all();
    }
}
