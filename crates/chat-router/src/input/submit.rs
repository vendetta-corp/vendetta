//! Prompt assembly, media/document staging, reply quoting, and guarded submission.

use super::super::*;
use super::{Command, Target};
use crate::{app_wire::quoted_json, places::Words};

/// `update` with an id its message keeps if it has to wait, so the worker's log has it once
/// however often it is tried.
fn with_request(update: &Incoming) -> Result<Incoming> {
    let mut update = update.clone();
    if update.request.is_none() {
        update.request = Some(vendetta_protocol_rt::process::uuid()?);
    }
    Ok(update)
}

impl Router {
    /// The prompt built from the input and its media, and its guarded submission.
    pub(in super::super) fn submit_input(
        &mut self,
        update: &Incoming,
        initial: Option<&Agent>,
        input: &Command,
        target: &Target,
        current: Agent,
    ) -> Result<()> {
        let text = input.text.as_ref();
        let root = target.root;
        let key = target.key.clone();
        let index = target.index;
        let mut voice_transcript = None;
        let mut reply_transcript = None;
        let mut album_reply_transcripts = Vec::new();
        let mut cut = Vec::new();
        // Its worker keeps it with its files, whatever its agent does now.
        let goes_saved = initial.is_none() && self.goes_saved(update, &current);
        // What the text names on the agent's computer.
        let mut files = Vec::new();
        if let Some(heard) = &update.heard_voice {
            if current.id != heard.agent.0
                || current.process_key != heard.agent.1
                || current.conversation_key != heard.agent.2
            {
                return self.rejected_input(update, Refusal::AgentChanged, "Agent changed or started a question while transcribing. The voice prompt was not submitted.");
            }
            if let Some(said) = &heard.voice {
                voice_transcript = Some(said.text.clone());
                if said.cut {
                    cut.push((
                        "Your voice note",
                        update.voice.as_ref().map(|v| v.duration),
                        said.seconds,
                    ));
                }
            }
            for (number, said) in &heard.replies {
                if said.cut {
                    cut.push(("The voice note you replied to", None, said.seconds));
                }
                if *number == 0 {
                    reply_transcript = Some(said.text.clone());
                } else {
                    album_reply_transcripts.push((number + 1, said.text.clone()));
                }
            }
        }
        if let Some(pending) = &update.marks
            && let Some(heard) = &pending.heard
            && (current.id != heard.agent.0
                || current.process_key != heard.agent.1
                || current.conversation_key != heard.agent.2)
        {
            return self.rejected_input(update, Refusal::AgentChanged, "Agent changed or started a question while transcribing. The marked message was not sent.");
        }
        let text = voice_transcript.as_deref().unwrap_or(text);
        let text = update
            .marks
            .as_ref()
            .and_then(|pending| pending.heard.as_ref())
            .and_then(|heard| heard.said.as_deref())
            .unwrap_or(text);
        // Saved as they are, its recordings are transcribed while it waits.
        let hears = goes_saved && hearing::has_unheard(update);
        let mut prompt = Words::from(text);
        if hears && let Some(id) = hearing::own_words(update) {
            prompt.place(id, false);
        }
        // Marked pictures are images of the block, not an album with captions.
        if update.media_group_id.is_some() && update.marks.is_none() {
            prompt = Words::default();
            for (number, member) in std::iter::once(update).chain(&update.album).enumerate() {
                prompt.push_str(&format!(
                    "Album member {} caption (quoted): {}\n",
                    number + 1,
                    quoted_json(member.text.as_deref().unwrap_or_default())
                ));
                if let Some(reply) = &member.reply_photo {
                    prompt.push_str(&format!(
                        "Member {} replied-to image caption (quoted): {}\n",
                        number + 1,
                        quoted_json(reply.caption.as_deref().unwrap_or_default())
                    ));
                }
            }
        }
        if let Some(reply) = &update.reply_photo {
            prompt = prompt.after(format!(
                "Image 1 is the replied-to image. Original caption (quoted):\n{}\n\nCurrent message{}:\n",
                quoted_json(reply.caption.as_deref().unwrap_or_default()),
                if update.photo.is_some() {
                    " (image 2 is attached)"
                } else {
                    ""
                },
            ));
        }
        if let Some(pending) = &update.marks {
            let block = match hears {
                true => pending.block_to_hear(hearing::of_mark),
                false => pending.block().into(),
            };
            if prompt.is_blank() {
                prompt = block;
            } else {
                prompt.push_str("\n\n");
                prompt.append(block);
            }
        }
        let mut documents = Vec::new();
        let mut document_bytes = 0usize;
        for (document, caption, label) in
            std::iter::once(update)
                .chain(&update.album)
                .flat_map(|member| {
                    member
                        .reply_document
                        .as_ref()
                        .map(|reply| {
                            (
                                &reply.document,
                                reply.caption.as_deref(),
                                "Replied-to document",
                            )
                        })
                        .into_iter()
                        .chain(
                            member.document.as_ref().map(|document| {
                                (document, member.text.as_deref(), "Current document")
                            }),
                        )
                })
        {
            if current.sandbox.is_some() {
                return self.rejected_input(
                    update,
                    Refusal::SandboxDocuments, if document.video {
                        "Videos cannot reach an agent in a project sandbox yet. Nothing was submitted."
                    } else {
                        "Documents cannot reach an agent in a project sandbox yet. Nothing was submitted."
                    },
                );
            }
            if documents.len() >= 10 {
                return self.rejected_input(
                    update,
                    Refusal::TooMany,
                    "The album and references exceed ten documents. Nothing was submitted.",
                );
            }
            if !self.attachments_go(update, &current, index, root && initial.is_none())? {
                return Ok(());
            }
            if document.kept {
                // Kept by the transport as a file: copied, never held whole.
                self.beat();
                let source = self.transport.unrecorded().kept_file(document);
                let source = self.input_preflight(update, source)?;
                let mime = document
                    .mime_type
                    .as_deref()
                    .unwrap_or("application/octet-stream");
                // Written where its agent reads it: here, or on its worker.
                let path = if self.files_unreachable(&current) {
                    self.stage_kept(
                        &current,
                        &source,
                        document.video,
                        mime,
                        document.file_name.as_deref(),
                    )
                } else {
                    self.media.put_file(
                        &source,
                        document.video,
                        mime,
                        document.file_name.as_deref(),
                    )
                };
                let path = self.input_preflight(update, path)?;
                if !self.attachments_go(update, &current, index, root && initial.is_none())? {
                    return Ok(());
                }
                files.push(path.to_string_lossy().into_owned());
                documents.push(vendetta_media::document_entry(
                    if document.video {
                        "Current video"
                    } else {
                        label
                    },
                    document.file_name.as_deref(),
                    document.mime_type.as_deref(),
                    caption,
                    &path,
                )?);
                continue;
            }
            if document
                .size
                .is_some_and(|size| size > vendetta_media::MAX_DOCUMENT_BYTES as u64)
            {
                return self.rejected_input(
                    update,
                    Refusal::TooLarge,
                    "Document exceeds the 20 MiB limit. Nothing was submitted.",
                );
            }
            self.beat();
            let bytes = self.transport.unrecorded().download_document(document);
            let bytes = self.input_preflight(update, bytes)?;
            document_bytes = document_bytes.saturating_add(bytes.len());
            if document_bytes > 40 * 1024 * 1024 {
                return self.rejected_input(
                    update,
                    Refusal::TooLarge,
                    "Documents exceed the combined 40 MiB limit. Nothing was submitted.",
                );
            }
            if bytes.len() > vendetta_media::MAX_DOCUMENT_BYTES {
                return self.rejected_input(
                    update,
                    Refusal::TooLarge,
                    "Document exceeds the 20 MiB limit. Nothing was submitted.",
                );
            }
            if !self.attachments_go(update, &current, index, root && initial.is_none())? {
                return Ok(());
            }
            let path = if self.files_unreachable(&current) {
                let extension =
                    vendetta_media::photo_cache::document_extension(document.file_name.as_deref());
                self.stage_file(
                    &current,
                    &mut bytes.as_slice(),
                    bytes.len() as u64,
                    false,
                    extension,
                )
            } else {
                self.media
                    .put_document(&bytes, document.file_name.as_deref())
            };
            let path = self.input_preflight(update, path)?;
            if !self.attachments_go(update, &current, index, root && initial.is_none())? {
                return Ok(());
            }
            files.push(path.to_string_lossy().into_owned());
            documents.push(vendetta_media::document_entry(
                label,
                document.file_name.as_deref(),
                document.mime_type.as_deref(),
                caption,
                &path,
            )?);
        }
        if !documents.is_empty() {
            prompt = prompt.after(vendetta_media::with_documents(&documents, ""));
        }
        let mut images = Vec::new();
        let mut image_bytes = 0usize;
        let photo_count = std::iter::once(update)
            .chain(&update.album)
            .map(|member| {
                usize::from(member.photo.is_some()) + usize::from(member.reply_photo.is_some())
            })
            .sum::<usize>();
        if photo_count > 10 {
            return self.rejected_input(update, Refusal::TooMany, "The input and references exceed ten photos. Nothing was submitted; no file fallback was used.");
        }
        for photo in std::iter::once(update)
            .chain(&update.album)
            .flat_map(|member| {
                [
                    member.reply_photo.as_ref().map(|reply| &reply.photo),
                    member.photo.as_ref(),
                ]
                .into_iter()
                .flatten()
            })
        {
            if photo
                .size
                .is_some_and(|size| size > vendetta_media::MAX_IMAGE_BYTES as u64)
            {
                return self.rejected_input(update, Refusal::TooLarge, "A photo exceeds the 8 MiB per-image limit. Nothing was submitted; no file fallback was used.");
            }
            self.beat();
            let image = match self.transport.unrecorded().download(photo) {
                Ok(image) => image,
                Err(error) => {
                    self.active()?;
                    delivery_event(DeliveryEvent::PreflightFailed, update, Some(&error));
                    return self.rejected_input(update, Refusal::UnreadablePhoto, "A photo could not be downloaded or validated as a supported image within the 8 MiB per-image limit. Nothing was submitted; no file fallback was used.");
                }
            };
            image_bytes = image_bytes.saturating_add(image.bytes().len());
            if image_bytes > 16 * 1024 * 1024 {
                return self.rejected_input(update, Refusal::TooLarge, "Photos and references exceed the combined 16 MiB image limit. Nothing was submitted; no file fallback was used.");
            }
            if goes_saved {
                let path = self.photo_file(&current, &image);
                let path = self.input_preflight(update, path)?;
                files.push(path.to_string_lossy().into_owned());
                if !prompt.is_empty() {
                    prompt.push_str("\n\n");
                }
                prompt.push_str(&vendetta_protocol::with_photo_file("", &path));
                continue;
            }
            let fresh = self.target(&key, root && initial.is_none());
            let fresh = match fresh {
                Ok(fresh) => fresh,
                Err(error) if self.unlisted(&error) => {
                    return self.input_preflight(update, Err(error));
                }
                Err(_) => {
                    return self.rejected_input(
                        update,
                        Refusal::AgentChanged,
                        "The photo input's bound agent is unavailable. Nothing was submitted.",
                    );
                }
            };
            if fresh.id == current.id
                && fresh.process_key == current.process_key
                && fresh.conversation_key == current.conversation_key
                && self.hold_behind_state(index, update, &fresh)?
            {
                return Ok(());
            }
            if fresh.id != current.id
                || fresh.process_key != current.process_key
                || fresh.conversation_key != current.conversation_key
                || !matches!(
                    fresh.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
                || fresh.question_pending
            {
                return self.rejected_input(update, Refusal::AgentChanged, "The agent changed or input became blocked while downloading photos. Nothing was submitted.");
            }
            let native = self.has(current.provider.as_str(), Capability::NativeImages);
            // A message that is saved names a file that lasts as long as it waits.
            let saves = current.saves_messages && current.sandbox.is_none();
            let away = !native && !saves && self.files_unreachable(&current);
            if current.sandbox.is_some() || away {
                // A sandbox agent's photos, or another machine's agent's, go as
                // bytes; its worker writes them where it reads them when its
                // provider takes no native images. Nothing is written here for
                // an agent that cannot read it.
                let inspection = self.question_state(&fresh);
                let inspection = self.input_preflight(update, inspection)?;
                if inspection.question.is_some() && !self.goes_past_card(&fresh, update) {
                    return self.rejected_input(
                        update,
                        Refusal::QuestionOpen,
                        "A question is active. Answer it first; the photo was not submitted.",
                    );
                }
                images.push(image);
            } else if native {
                let inspection = self.question_state(&fresh);
                let inspection = self.input_preflight(update, inspection)?;
                let question =
                    inspection.question.is_some() && !self.goes_past_card(&fresh, update);
                if !inspection.images_supported || question {
                    let reason = if question {
                        Refusal::QuestionOpen
                    } else {
                        Refusal::NoImages
                    };
                    return self.rejected_input(update, reason, "Native photo input is unavailable or a question is active. Reload the installed provider integration, then retry; no file-path fallback was used.");
                }
                images.push(image);
            } else {
                let path = self.photo_file(&current, &image);
                let path = self.input_preflight(update, path)?;
                files.push(path.to_string_lossy().into_owned());
                if !prompt.is_empty() {
                    prompt.push_str("\n\n");
                }
                prompt.push_str(&vendetta_protocol::with_photo_file("", &path));
            }
        }
        if let Some(transcript) = reply_transcript {
            prompt = prompt.after(format!(
                "Replied-to voice message (transcribed, quoted context):\n{}\n\nCurrent message:\n",
                quoted_json(&transcript)
            ));
        }
        if hears {
            for (number, id) in hearing::replied(update) {
                if number == 0 {
                    let mut before =
                        Words::from("Replied-to voice message (transcribed, quoted context):\n");
                    before.place(id, true);
                    before.push_str("\n\nCurrent message:\n");
                    prompt = prompt.after(before);
                } else {
                    prompt.push_str(&format!(
                        "\nAlbum member {} replied-to voice (transcribed, quoted context): ",
                        number + 1
                    ));
                    prompt.place(id, true);
                    prompt.push_str("\n");
                }
            }
        }
        for (number, transcript) in album_reply_transcripts {
            prompt.push_str(&format!(
                "\nAlbum member {number} replied-to voice (transcribed, quoted context): {}\n",
                quoted_json(&transcript)
            ));
        }
        // A replied-to text message is quoted once, however many album members
        // reply to it. A quote that cannot be built never leaves a bare reply.
        let mut quoted: Vec<&crate::ReplyText> = Vec::new();
        for (number, member) in std::iter::once(update).chain(&update.album).enumerate() {
            let Some(reply) = &member.reply_text else {
                continue;
            };
            if quoted
                .iter()
                .any(|seen| seen.owner == reply.owner && seen.text == reply.text)
            {
                continue;
            }
            quoted.push(reply);
            let quote = quote_excerpt(&reply.text);
            if quote.is_empty() {
                return self.rejected_input(
                    update,
                    Refusal::EmptyQuote,
                    "The replied-to message has no text to quote. Nothing was submitted.",
                );
            }
            let author = if reply.owner { "the user" } else { "the agent" };
            let quote = quoted_json(&quote);
            if number == 0 {
                prompt = prompt.after(format!(
                    "Replied-to message from {author} (quoted context):\n{quote}\n\nCurrent message:\n"
                ));
            } else {
                prompt.push_str(&format!(
                    "\nAlbum member {} replied-to message from {author} (quoted context): {quote}\n",
                    number + 1
                ));
            }
        }
        if let Some(item) = &update.reply_item {
            let quoted = progress::ProgressReply {
                text: quote_excerpt(&item.text),
                ..item.clone()
            };
            prompt = prompt.after(format!("{}\n\nCurrent message:\n", quoted.quote()));
        }
        if let Some(preamble) = &update.preamble {
            prompt = prompt.after(format!("{preamble}\n"));
        }
        if let Some(postscript) = &update.postscript {
            prompt.push_str(&format!("\n\n{postscript}"));
        }
        if prompt.text.len() > 65536 {
            return self.rejected_input(
                update,
                Refusal::InvalidText,
                "Your message and reply context exceed 65536 UTF-8 bytes. Nothing was submitted.",
            );
        }
        if (update.document.is_some()
            || update.reply_document.is_some()
            || update.media_group_id.is_some())
            && !self.attachments_go(update, &current, index, root && initial.is_none())?
        {
            return Ok(());
        }
        // Its own stop still ends as one.
        if !matches!(
            self.state.topics[index].pending,
            Some(Pending::Terminate { .. })
        ) {
            self.state.topics[index].pending = Some(Pending::Input {
                sequence: update.sequence,
            });
        }
        if !images.is_empty() || Self::request_of(update, &current).is_none() {
            self.disown(update.sequence);
        }
        self.save()?;
        self.active()?;
        delivery_event(DeliveryEvent::Dispatching, update, None);
        let update = &with_request(update)?;
        let saved = images.is_empty() && Self::request_of(update, &current).is_some();
        self.name_row(update, &current, &prompt.text, saved);
        if !images.is_empty() {
            let receipt = self
                .control
                .send_image(
                    &current.id,
                    &images,
                    &prompt.text,
                    update.request.as_deref().unwrap_or_default(),
                )
                .map_err(
                    |error| match sandboxes::SandboxRefused::from_error(&error) {
                        Some(refused) => refused.into(),
                        None => anyhow::anyhow!("Native photo input outcome is uncertain"),
                    },
                );
            self.finish_send_message(
                super::sending::SendTarget {
                    update,
                    key: &key,
                    current: &current,
                },
                super::sending::SentMessage {
                    images_empty: false,
                    voice_transcript,
                    cut,
                },
                receipt,
            )
        } else {
            self.dispatch_send_message(
                (update, saved),
                &key,
                &current,
                (prompt, files),
                voice_transcript,
                cut,
            )
        }
    }
}
