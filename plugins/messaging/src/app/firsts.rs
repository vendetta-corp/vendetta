//! A new agent's first message, held until its chat exists and then shown
//! there.
use super::*;

/// How long a new agent's first message waits for its chat.
pub(super) const FIRST_MESSAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// New agents' first messages held at once.
pub(super) const MAX_FIRST_MESSAGES: usize = 16;

/// A new agent's first message as its chat will show it.
pub(crate) struct FirstMessage {
    pub text: Option<String>,
    /// A voice note's transcript, which went as the prompt.
    pub transcript: Option<String>,
    pub attachments: Vec<Attachment>,
    pub ts_ms: i64,
    pub at: std::time::Instant,
}

impl Hub {
    /// Holds a new agent's first message, which went through the worker, to
    /// show in its chat once that appears: the provider names its
    /// conversation, for OMP after its first turn.
    pub(crate) fn expect_first(&self, conversation_key: String, first: FirstMessage) {
        {
            let mut state = self.lock();
            state
                .first_messages
                .retain(|_, held| held.at.elapsed() < FIRST_MESSAGE_WAIT);
            if state.first_messages.len() >= MAX_FIRST_MESSAGES {
                return;
            }
            state.first_messages.insert(conversation_key, first);
        }
        self.show_firsts();
    }

    /// Shows each held first message whose chat has appeared, as the owner's
    /// message, never delivered again. Its text is the prompt's, so the
    /// transcript's copy of it is the same message to clients.
    pub(crate) fn show_firsts(&self) {
        let ready: Vec<(String, FirstMessage)> = {
            let mut state = self.lock();
            if state.first_messages.is_empty() {
                return;
            }
            let keys: Vec<(String, String)> = state
                .first_messages
                .keys()
                .filter_map(|key| {
                    let topic = state
                        .chats
                        .get(&vendetta_protocol::reference::conversation_hash(key))?;
                    Some((key.clone(), topic.clone()))
                })
                .collect();
            keys.into_iter()
                .filter_map(|(key, topic)| Some((topic, state.first_messages.remove(&key)?)))
                .collect()
        };
        for (topic, first) in ready {
            if let Err(error) = self.show_first(Some(topic), first) {
                eprintln!("app: a new agent's first message was not shown: {error:#}");
            }
        }
    }

    pub(super) fn show_first(&self, topic: Option<String>, first: FirstMessage) -> Result<()> {
        let mut state = self.lock();
        ensure!(
            topic.as_deref().is_some_and(|id| state.topic(id).is_some()),
            "Its chat is gone"
        );
        let id = state.next_id();
        let mut blobs = Vec::new();
        for (index, attachment) in first.attachments.into_iter().enumerate() {
            let kind = attachment.kind;
            blobs.push((
                kind,
                self.keep_owner_attachment(&mut state, id, index, attachment, &topic, true)?,
            ));
        }
        let kind = match blobs.as_slice() {
            [] => Kind::Text,
            [(AttachmentKind::Photo, _)] => Kind::Image,
            [(AttachmentKind::Voice, _)] => Kind::Voice,
            [(AttachmentKind::Document, _)] => Kind::Document,
            [(AttachmentKind::Video, _)] => Kind::Video,
            _ => Kind::Album,
        };
        let mut message = wire::Message::new(
            id.to_string(),
            topic,
            Sender::Owner,
            first.ts_ms,
            kind,
            first.text.unwrap_or_default(),
        );
        message.blobs = blobs.into_iter().map(|(_, blob)| blob).collect();
        message.transcript = first.transcript;
        state.push_message(message);
        drop(state);
        self.changed.notify_all();
        Ok(())
    }
}
