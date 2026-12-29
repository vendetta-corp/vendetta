//! What the router shows of a conversation: its log's rows as messages, tool calls, spoken and transcribed notes, and input delivery.
use super::*;

/// A row of the message log as the chat shows it, with the media its reply carries (`blobs`); none
/// for one that shows nothing.
pub(crate) fn entry_message(
    hub: &Hub,
    state: &State,
    topic: &Option<String>,
    entry: &crate::HistoryEntry,
    blobs: Vec<wire::BlobRef>,
) -> Option<wire::Message> {
    // Prompts Vendetta delivered show as the owner wrote them; a photo
    // alone is already in the chat as the photo. One someone else
    // sent in the owner's place shows as it was sent.
    // A marked prompt reads back its marks; the text is what precedes them.
    let paged = (entry.owner && entry.origin.is_none())
        .then(|| crate::page_marks::parse(&entry.text))
        .flatten();
    let marked = (entry.owner && entry.origin.is_none() && paged.is_none())
        .then(|| crate::marks::parse(&entry.text))
        .flatten();
    let (text, page) = if entry.owner && entry.origin.is_some() {
        (entry.text.trim().to_owned(), None)
    } else if let Some(read) = &paged {
        (
            owner_text(read.before)
                .map(|(text, _)| text)
                .unwrap_or_default(),
            None,
        )
    } else if let Some(read) = &marked {
        // Spoken text comes back exactly as it went.
        if read.voice.message {
            (read.before.to_owned(), None)
        } else {
            owner_text(read.before).unwrap_or_default()
        }
    } else if entry.owner {
        owner_text(&entry.text)?
    } else {
        (entry.text.clone(), None)
    };
    let mut message = wire::Message::new(
        String::new(),
        topic.clone(),
        if entry.owner {
            Sender::Owner
        } else {
            Sender::Agent
        },
        entry.ts_ms,
        Kind::Text,
        text,
    );
    message.page = page;
    if let Some(read) = paged {
        message.page_marks = read.shown;
        message.same.push(crate::page_marks::key(read.block));
    }
    if let Some(read) = marked {
        let media = hub.media();
        message.marked = read
            .items
            .iter()
            .map(|item| {
                let mut reference = media.blob_ref(&item.id).unwrap_or_else(|| gone(item));
                // The tracks its marks named: from the store while kept.
                reference.subtitles = item
                    .tracks
                    .iter()
                    .map(|track| {
                        media
                            .track_of(topic.as_deref(), &item.id, &track.id)
                            .and_then(|kept| media.subtitles(&[kept]).pop())
                            .unwrap_or_else(|| wire::Subtitle {
                                id: track.id.clone(),
                                file_name: track.file_name.clone(),
                                role: track.role,
                                label: track.label.clone(),
                                language: None,
                                cues: 0,
                            })
                    })
                    .collect();
                reference
            })
            .collect();
        message.marks = read.marks;
        message.same.push(crate::marks::key(read.block));
        // Spoken notes and text come back as transcripts, without audio.
        if read.voice.message {
            message.spoken.push(wire::Spoken {
                mark: None,
                blob: None,
                transcript: Some(std::mem::take(&mut message.text)),
            });
        }
        message
            .spoken
            .extend(
                read.voice
                    .notes
                    .into_iter()
                    .map(|(mark, transcript)| wire::Spoken {
                        mark: Some(mark),
                        blob: None,
                        transcript: Some(transcript),
                    }),
            );
    }
    if entry.response {
        // Text between steps shows as a turn's response, like live progress.
        message.format = TextFormat::Progress;
        message.responses = vec![std::mem::take(&mut message.text)];
        if entry.thinking {
            message.thinking = vec![0];
        }
    } else if !entry.owner {
        message.format = TextFormat::Markdown;
        message.anchor = entry.anchor.clone().filter(|anchor| valid_anchor(anchor));
        // Its photos and videos ride on it, keyed as their live messages are.
        if let Some(anchor) = &message.anchor {
            for blob in blobs {
                message.same.push(wire::media_key(anchor, &blob.id));
                message.blobs.push(blob);
            }
        }
    } else if let Some(origin) = &entry.origin {
        message.format = TextFormat::Markdown;
        message.origin = Some(state.wire_origin(origin));
    }
    message.history = true;
    crate::app_wire::derive(&mut message);
    state.link_refs(&mut message);
    Some(message)
}

impl App {
    pub(super) fn show_spoken(
        &mut self,
        destination: &Destination,
        message_id: &str,
        transcripts: &[(Option<u32>, String)],
        key: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            return Ok(false);
        };
        if message.from != Sender::Owner || message.spoken.is_empty() {
            return Ok(false);
        }
        for spoken in &mut message.spoken {
            spoken.transcript = transcripts
                .iter()
                .find(|(mark, _)| *mark == spoken.mark)
                .map(|(_, text)| text.clone());
        }
        if !key.is_empty() {
            message.same.push(key.into());
        }
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    pub(super) fn show_transcription(
        &mut self,
        destination: &Destination,
        message_id: &str,
        text: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            return Ok(false);
        };
        if message.from != Sender::Owner || message.kind != Kind::Voice {
            return Ok(false);
        }
        message.transcript = Some(text.into());
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    pub(super) fn input_delivery(
        &mut self,
        destination: &Destination,
        message_id: &str,
        delivery: Option<wire::Receipt>,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            state.follow_by_id(wire::MessageReceipt {
                topic,
                id: message_id.to_owned(),
                receipt: delivery,
                cancellable: false,
                reason: None,
            });
            drop(state);
            self.hub.changed.notify_all();
            // A device without the message sees nothing of a dropped one: the chat says it.
            return Ok(delivery != Some(wire::Receipt::Dropped));
        };
        // Only a wait ends in not knowing: what is settled stays as it was told.
        if delivery.is_none() && message.receipt != Some(wire::Receipt::Waiting) {
            return Ok(false);
        }
        // What it waited for is over: whoever holds it now says so again.
        let said = message.receipt == Some(wire::Receipt::Waiting)
            && message.outcome != Some(wire::Outcome::Rejected)
            && message.reason.take().is_some();
        if message.from != Sender::Owner || (message.receipt == delivery && !said) {
            return Ok(message.from == Sender::Owner);
        }
        message.receipt = delivery;
        // Cancel is offered only while it waits.
        if delivery != Some(wire::Receipt::Waiting) {
            message.cancellable = false;
        }
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    pub(super) fn input_cancellable(
        &mut self,
        destination: &Destination,
        message_id: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            let Some(mut held) = state.followed(&topic, message_id).cloned() else {
                return Ok(false);
            };
            held.cancellable = true;
            state.follow_by_id(held);
            drop(state);
            self.hub.changed.notify_all();
            return Ok(true);
        };
        if message.from != Sender::Owner || message.receipt != Some(wire::Receipt::Waiting) {
            return Ok(false);
        }
        if message.cancellable {
            return Ok(true);
        }
        message.cancellable = true;
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    pub(super) fn input_waits(
        &mut self,
        destination: &Destination,
        message_id: &str,
        why: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            let Some(mut held) = state.followed(&topic, message_id).cloned() else {
                return Ok(false);
            };
            if held.reason.as_deref() != Some(why) {
                held.reason = Some(why.into());
                state.follow_by_id(held);
                drop(state);
                self.hub.changed.notify_all();
            }
            return Ok(true);
        };
        if message.from != Sender::Owner || message.receipt != Some(wire::Receipt::Waiting) {
            return Ok(false);
        }
        if message.reason.as_deref() != Some(why) {
            message.reason = Some(why.into());
            state.emit_edit(&topic, message_id);
            drop(state);
            self.hub.changed.notify_all();
        }
        Ok(true)
    }

    pub(super) fn show_tools(&mut self, destination: &Destination, tools: &[wire::ToolCall]) {
        let mut state = self.hub.lock();
        let Ok(Some(topic)) = Self::check(&state, destination) else {
            return;
        };
        if state.tools.get(&topic).map_or(&[][..], Vec::as_slice) == tools {
            return;
        }
        if tools.is_empty() {
            state.tools.remove(&topic);
        } else {
            state.tools.insert(topic.clone(), tools.to_vec());
        }
        let meta = state.persisted.topics.get(&topic).expect("checked").clone();
        // A chat not shown running yet gets them with its state.
        if parse_name(&meta.name).0 == TopicState::Running {
            state.emit_topic(&meta);
            drop(state);
            self.hub.changed.notify_all();
        }
    }

    pub(super) fn show_subagents(
        &mut self,
        destination: &Destination,
        subagents: &[wire::Subagent],
    ) {
        let mut state = self.hub.lock();
        let Ok(Some(topic)) = Self::check(&state, destination) else {
            return;
        };
        if state.subagents.get(&topic).map_or(&[][..], Vec::as_slice) == subagents {
            return;
        }
        if subagents.is_empty() {
            state.subagents.remove(&topic);
        } else {
            state.subagents.insert(topic.clone(), subagents.to_vec());
        }
        let meta = state.persisted.topics.get(&topic).expect("checked").clone();
        if parse_name(&meta.name).0 != TopicState::Exited {
            state.emit_topic(&meta);
            drop(state);
            self.hub.changed.notify_all();
        }
    }

    /// Holds the chat's Progress for the snapshot and announces it.
    pub(super) fn show_progress(
        &mut self,
        destination: &Destination,
        progress: Option<&wire::Progress>,
    ) {
        let mut state = self.hub.lock();
        let Ok(Some(topic)) = Self::check(&state, destination) else {
            return;
        };
        let progress = progress.cloned().map(|mut progress| {
            state.link_progress(&mut progress, Some(&topic));
            progress
        });
        if state.progress.get(&topic) == progress.as_ref() {
            return;
        }
        match &progress {
            Some(progress) => state.progress.insert(topic.clone(), progress.clone()),
            None => state.progress.remove(&topic),
        };
        let event = wire::AgentProgress { topic, progress };
        state.emit(wire::frame("agent_progress", &event));
        drop(state);
        self.hub.changed.notify_all();
    }
}
