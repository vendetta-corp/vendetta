//! Timers, alerts, and person notes the router delivers to the app.
use super::*;
use vendetta_protocol::rpc::group_chats::HARNESS as GROUP;

impl App {
    /// A countdown to alert `id`, posted quietly: no push, and not unread
    /// until it rings.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn timer_started(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        ends_ms: i64,
        _sound: wire::AlertSound,
        origin: Option<&wire::Origin>,
        notice: Option<&wire::Notice>,
    ) -> Result<()> {
        ensure!(!text.trim().is_empty(), "Empty timer");
        let mut state = self.hub.lock();
        ensure!(state.timer(id).is_none(), "That timer is already shown");
        let topic = destination
            .and_then(|destination| Self::check(&state, destination).ok())
            .flatten();
        let message_id = state.next_id().to_string();
        let mut message = wire::Message::new(
            message_id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.timer = Some(wire::Timer {
            id: id.to_string(),
            ends_ms,
            state: wire::TimerState::Running,
        });
        // Only the root chat names its source: an agent's chat is the agent.
        message.origin = origin.filter(|_| message.topic.is_none()).cloned();
        message.notice = notice.filter(|_| message.topic.is_none()).cloned();
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// An agent message with the alert's text that sounds: unread as usual,
    /// and pushed with its sound to every device not in the foreground. A
    /// running timer for it rings in place; otherwise it is a new message, in
    /// the root chat when its chat was deleted meanwhile.
    pub(super) fn alert(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        sound: wire::AlertSound,
        origin: Option<&wire::Origin>,
        notice: Option<&wire::Notice>,
    ) -> Result<()> {
        ensure!(!text.trim().is_empty(), "Empty alert");
        let mut state = self.hub.lock();
        if let Some((topic, message_id, wire::TimerState::Running)) = state.timer(id) {
            let mut rung = state
                .message(&topic, &message_id)
                .context("Unknown timer message")?
                .clone();
            rung.alert = Some(sound);
            if let Some(timer) = rung.timer.as_mut() {
                timer.state = wire::TimerState::Done;
            }
            // Pushed before it counts, so the badge counts it once.
            notify(&mut state, &rung);
            *state
                .message_mut(&topic, &message_id)
                .context("Unknown timer message")? = rung;
            state.emit_edit(&topic, &message_id);
            drop(state);
            self.hub.changed.notify_all();
            return Ok(());
        }
        // A group's is of a row its chat has already: it only sounds, and opens that.
        let group = notice
            .and_then(|notice| notice.target.as_ref())
            .and_then(|target| {
                (target.kind == GROUP).then(|| state.group_topic(target.name.as_deref()?))?
            });
        let topic = destination
            .and_then(|destination| Self::check(&state, destination).ok())
            .flatten();
        let message_id = state.next_id().to_string();
        let mut message = wire::Message::new(
            message_id,
            group.clone().or(topic),
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.alert = Some(sound);
        if group.is_some() {
            notify(&mut state, &message);
            drop(state);
            self.hub.changed.notify_all();
            return Ok(());
        }
        // Only the root chat names its source: an agent's chat is the agent.
        message.origin = origin.filter(|_| message.topic.is_none()).cloned();
        message.notice = notice.filter(|_| message.topic.is_none()).cloned();
        notify(&mut state, &message);
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// A note between the people of a shared chat: an owner-side message
    /// with its `note`, one content key across its live and read-back copies,
    /// and a push to this person's devices when it mentions them.
    pub(super) fn show_person_note(
        &mut self,
        destination: &Destination,
        note: &crate::PersonNote,
        live: bool,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = if live {
            state.next_id()
        } else {
            (note.at_ms.max(0) as u64)
                .saturating_mul(1000)
                .saturating_add(500 + note.id % 500)
        };
        let mut message = wire::Message::new(
            id.to_string(),
            topic,
            Sender::Owner,
            note.at_ms,
            Kind::Text,
            note.text.clone(),
        );
        message.history = !live;
        message.note = Some(wire::Note {
            by: note.from.clone(),
            mentions: note.mentions.clone(),
        });
        message.same = vec![format!("note:{}", note.id)];
        if live && note.for_me() {
            notify_note(&mut state, &message, &note.from.display_name);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// Stops alert `id`'s running timer, silently.
    pub(super) fn timer_cancelled(
        &mut self,
        _destination: Option<&Destination>,
        id: u64,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let Some((topic, message_id, wire::TimerState::Running)) = state.timer(id) else {
            return Ok(());
        };
        if let Some(timer) = state
            .message_mut(&topic, &message_id)
            .and_then(|message| message.timer.as_mut())
        {
            timer.state = wire::TimerState::Cancelled;
        }
        state.emit_edit(&topic, &message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }
}
