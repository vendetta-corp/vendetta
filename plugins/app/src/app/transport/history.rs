//! What the router shows of a conversation's past and present: history,
//! tool calls, spoken and transcribed notes, and input delivery.
use super::*;
use vendetta_protocol::rpc::conversation::GivenRow;

/// Transcript entries keep one ID across restarts, ordered by their time. Live
/// IDs are a millisecond times 1000 plus a small count, so the upper half is free.
pub(super) fn history_id(ts_ms: i64, key: u64) -> u64 {
    (ts_ms.max(0) as u64)
        .saturating_mul(1000)
        .saturating_add(500 + key % 500)
}

/// Those of this chat's own sends that `text`, an owner prompt read from the
/// transcript, is, two or more in a row, joined: a harness that runs prompts
/// queued behind a turn as one records them so (agy line by line, Claude a
/// blank line between), and the chat already shows each. The router parts
/// what the worker still lists; this needs no listing. Only of those `may` takes.
fn joined_sends<'a>(
    messages: impl IntoIterator<Item = &'a wire::Message>,
    text: &str,
    may: &dyn Fn(&wire::Message) -> bool,
) -> Option<Vec<&'a str>> {
    let text = text.trim();
    if !text.contains('\n') {
        return None;
    }
    let sends: Vec<(&str, bool, [String; 2])> = messages
        .into_iter()
        .filter(|shown| !shown.history && shown.from == Sender::Owner && shown.origin.is_none())
        .filter(|shown| crate::app::histories::in_a_turn(shown))
        .map(|shown| {
            let sent = match (shown.kind, &shown.transcript) {
                (Kind::Voice, Some(transcript)) => crate::app_wire::as_sent(transcript.trim()),
                _ => crate::app_wire::as_sent(shown.text.trim()),
            };
            (shown.id.as_str(), may(shown), sent)
        })
        .collect();
    // As a chat of their own has them, or one shared with them.
    (0..2).find_map(|shared| {
        let sends = sends.iter();
        joins(
            sends.map(|(id, may, send)| (*id, *may, &*send[shared])),
            text,
        )
    })
}

/// The two or more of `sends` in a row, by their IDs, that `text` is, a line break or a blank
/// line between each. One without text (a photo alone) left none in it.
fn joins<'a, 'b>(
    sends: impl Iterator<Item = (&'a str, bool, &'b str)>,
    text: &str,
) -> Option<Vec<&'a str>> {
    let sends: Vec<(&str, bool, &str)> = sends.filter(|(.., send)| !send.is_empty()).collect();
    (0..sends.len()).find_map(|start| {
        let mut rest = text;
        for (count, (_, may, send)) in sends[start..].iter().enumerate() {
            if count > 0 {
                rest = rest
                    .strip_prefix("\n\n")
                    .or_else(|| rest.strip_prefix('\n'))?;
            }
            rest = rest.strip_prefix(send).filter(|_| *may)?;
            if rest.is_empty() {
                let joined = &sends[start..=start + count];
                return (count > 0).then(|| joined.iter().map(|(id, ..)| *id).collect());
            }
        }
        None
    })
}

/// A transcript entry as the chat shows it, with the media its reply carries (`blobs`); none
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
        history_id(entry.ts_ms, entry.key).to_string(),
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

    /// The messages of `entries` the chat doesn't show yet, oldest first. A live message there
    /// stands for its own entry, and for no other of the same words.
    fn lacking(
        &self,
        state: &mut State,
        topic: &Option<String>,
        entries: &[crate::HistoryEntry],
        mut media: HashMap<usize, Vec<wire::BlobRef>>,
    ) -> Vec<wire::Message> {
        let shown = state.shown_ids(topic);
        let rows: HashMap<String, GivenRow> = entries
            .iter()
            .filter_map(|entry| {
                let row = GivenRow {
                    source: entry.source.clone()?,
                    ts_ms: entry.ts_ms,
                };
                Some((history_id(entry.ts_ms, entry.key).to_string(), row))
            })
            .collect();
        let entries = entries.iter().enumerate();
        let messages = entries
            .filter(|(_, entry)| !shown.contains(&history_id(entry.ts_ms, entry.key).to_string()))
            .filter_map(|(index, entry)| {
                let blobs = media.remove(&index).unwrap_or_default();
                entry_message(&self.hub, state, topic, entry, blobs)
            })
            .collect();
        let messages = state.unpaired(topic, messages);
        let mut now = state.name_rows_of_entries(topic, &rows);
        let held = state.messages.get(topic);
        let mut named: Vec<(String, GivenRow)> = Vec::new();
        let mut joined = |message: &wire::Message| {
            let own = message.from == Sender::Owner && message.origin.is_none();
            let Some(held) = held.filter(|_| own) else {
                return false;
            };
            // Each of them is that one row, but for those that are another: the same may have been
            // sent and joined before.
            if let Some(row) = rows.get(&message.id) {
                let is = |message: &wire::Message| message.sources == [row.source.as_str()];
                let free = |message: &wire::Message| {
                    message.sources.is_empty()
                        && crate::app::histories::may_be(message, row)
                        && !named.iter().any(|(id, _)| *id == message.id)
                };
                let sends = joined_sends(held, &message.text, &is).or_else(|| {
                    joined_sends(held, &message.text, &|message| is(message) || free(message))
                });
                let sends = sends.into_iter().flatten();
                let sends: Vec<_> = sends.map(|id| (id.to_owned(), row.clone())).collect();
                named.extend(sends);
            }
            joined_sends(held, &message.text, &|_| true).is_some()
        };
        let lacking = messages
            .into_iter()
            .filter(|message| !joined(message))
            .collect();
        for (id, row) in named {
            if state.name_row_of_entry(topic, &id, &row) {
                now.push(id);
            }
        }
        for id in now {
            self.hub.note_sent(state, topic, &id);
        }
        lacking
    }

    /// Shows the entries the chat lacks: its transcript as read (`catch_up`), else its newest
    /// prompts as its agent takes them.
    pub(super) fn show_entries(
        &mut self,
        destination: &Destination,
        entries: &[crate::HistoryEntry],
        catch_up: bool,
    ) -> Result<()> {
        let topic = Self::check(&self.hub.lock(), destination)?;
        // Of a chat nobody asked for, the newest alone.
        let tail = topic.as_deref().filter(|topic| {
            let newest = entries.last().map(|entry| entry.ts_ms);
            catch_up
                && entries.len() > 1
                && newest.is_some_and(|newest| self.hub.lock().tail_only(topic, newest))
        });
        let shown = tail.map_or(entries, |_| &entries[entries.len() - 1..]);
        let media = self.history_media(topic.as_deref(), shown)?;
        let mut state = self.hub.lock();
        if let Some(topic) = tail {
            state.set_tail(topic);
        }
        let topic = Self::check(&state, destination)?;
        let ids = shown.iter().map(|entry| history_id(entry.ts_ms, entry.key));
        let judged = state.judge_again(&topic, &ids.collect());
        let unsettled = state.own_unsettled(&topic);
        let mut batch = self.lacking(&mut state, &topic, shown, media);
        // One the owner's message stood for until now shows again, also where an app said it holds
        // it: by itself, once that message is told apart from it.
        let freed = state.judged(&topic, judged);
        let freed: Vec<_> = batch.extract_if(.., |m| freed.contains(&m.id)).collect();
        for mut message in freed {
            state.push_quiet(message.clone());
            message.same.clear();
            state.emit(json!({"type": "edit", "message": message}));
        }
        state.tell_settled(&topic, unsettled, &batch);
        // One frame for the whole backfill, so clients add it at once
        // instead of scrolling through it message by message.
        if !batch.is_empty() {
            let between = state.between(&topic, &batch);
            let older = state.before(&topic, &batch);
            for message in &batch {
                state.push_quiet(message.clone());
            }
            let copies = state.copies_beside(&topic, &batch);
            // What the chat says twice goes without content keys: a client would take the
            // second for the first.
            let mut sent = batch;
            for message in &mut sent {
                if state.says_again(message) {
                    message.same.clear();
                }
            }
            let mut event = json!({"type": "messages", "messages": sent});
            crate::app::histories::note_copies(&mut event, copies);
            if catch_up {
                event["catch_up"] = json!(true);
                if between {
                    event["between"] = json!(true);
                }
                if older {
                    event["older"] = json!(true);
                }
            }
            state.emit(event);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// A page of earlier messages an app asked for, from the transcript: to that app alone.
    pub(super) fn show_page(
        &mut self,
        page: &crate::HistoryPage,
        entries: &[crate::HistoryEntry],
        goes_on: bool,
    ) -> Result<()> {
        let Ok(topic) = Self::check(&self.hub.lock(), &page.destination) else {
            self.hub
                .lock()
                .histories
                .pages
                .retain(|held| held.id != page.id);
            return Ok(());
        };
        let media = self.history_media(topic.as_deref(), entries)?;
        let mut state = self.hub.lock();
        let messages = self.lacking(&mut state, &topic, entries, media);
        let oldest = entries.iter().map(|entry| entry.ts_ms).min();
        state.page_read(page, messages, goes_on.then_some(oldest).flatten());
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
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

#[cfg(test)]
mod joined_tests {
    use super::*;

    fn sent(text: &str, history: bool) -> wire::Message {
        let mut message =
            wire::Message::new("1".into(), None, Sender::Owner, 0, Kind::Text, text.into());
        message.history = history;
        message
    }

    #[test]
    fn a_prompt_joining_the_chats_own_sends_is_theirs() {
        let chat = [
            sent("earlier", false),
            sent("are u using the best voice model", false),
            sent("are u using the best voice model", false),
            sent("from the transcript", true),
        ];
        let doubled = "are u using the best voice model\nare u using the best voice model";
        assert!(joined_sends(&chat[..], doubled, &|_| true).is_some());
        assert!(
            joined_sends(
                &chat[..],
                "earlier\nare u using the best voice model",
                &|_| true
            )
            .is_some()
        );
        // One send alone pairs by its key; a line the chat never sent is the terminal's.
        assert!(joined_sends(&chat[..], "earlier", &|_| true).is_none());
        assert!(joined_sends(&chat[..], "earlier\ntyped in the terminal", &|_| true).is_none());
        assert!(joined_sends(&chat[..], "from the transcript\nearlier", &|_| true).is_none());
        // In a chat shared with them, each is a person's.
        let own = [sent("Vendetta: x", false), sent("y", false)];
        for joined in ["Vendetta: x\ny", "> Vendetta: x\ny"] {
            assert!(
                joined_sends(&own[..], joined, &|_| true).is_some(),
                "{joined}"
            );
        }
        assert!(joined_sends(&own[..], "> Vendetta: x\n> y", &|_| true).is_none());
        // Multi-line sends join the same.
        let lines = [sent("one\ntwo", false), sent("three", false)];
        assert!(joined_sends(&lines[..], "one\ntwo\nthree", &|_| true).is_some());
        assert!(joined_sends(&lines[..], "one\ntwo\nthree\nfour", &|_| true).is_none());
        // A blank line between, past a photo alone and a cancelled one.
        let mut held = [
            sent("one", false),
            sent("", false),
            sent("taken back", false),
            sent("two\n\nmore", false),
        ];
        held[2].receipt = Some(wire::Receipt::Cancelled);
        assert!(joined_sends(&held[..], "one\n\ntwo\n\nmore", &|_| true).is_some());
        assert!(joined_sends(&held[..], "one\n\n\ntwo\n\nmore", &|_| true).is_none());
        assert!(joined_sends(&held[..], "one two\n\nmore", &|_| true).is_none());
    }
}
