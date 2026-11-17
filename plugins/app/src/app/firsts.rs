//! A new agent's first message, shown in its chat as the owner's.
use super::*;

/// A new agent's first message as its chat will show it.
pub(crate) struct FirstMessage {
    pub text: Option<String>,
    /// A voice note's transcript, which went as the prompt.
    pub transcript: Option<String>,
    pub attachments: Vec<Attachment>,
    pub ts_ms: i64,
}

impl Hub {
    /// Shows it now; its message ID.
    pub(super) fn show_first(&self, topic: Option<String>, first: FirstMessage) -> Result<String> {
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
        Ok(id.to_string())
    }
}
