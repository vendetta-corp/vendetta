//! Owner input from devices: sends with attachments and marks, and button
//! presses, recorded as messages and queued for the router.
use super::*;

/// Owner input decoded by the server, already authenticated.
pub(crate) struct OwnerInput {
    pub client_id: String,
    /// The device that sent it, whose `client_id` is recorded with the
    /// message, so the same send again is answered with it; none for input
    /// the plugin makes itself.
    pub device: Option<String>,
    pub topic: Option<String>,
    pub text: Option<String>,
    pub reply_to: Option<String>,
    /// The item of the chat's Progress the message replies to.
    pub progress_item: Option<wire::ProgressItemTarget>,
    pub attachments: Vec<Attachment>,
    /// A blob ID of the page the text was sent from.
    pub page: Option<String>,
    /// The owner's marks on the replied-to message's media.
    pub marks: Vec<wire::Mark>,
    /// The owner's marks on plugin pages, checked against them.
    pub page_marks: Option<crate::page_marks::Resolved>,
    /// The line the agent's prompt starts with: the command marker.
    pub preamble: Option<String>,
    /// What the agent's prompt ends with: the command feed's notice.
    pub postscript: Option<String>,
}

pub(crate) struct Attachment {
    pub kind: AttachmentKind,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
    pub duration: Option<u32>,
    /// A marked picture: the numbers of the marks it shows.
    pub marks: Vec<u32>,
    /// A video's or document's checked upload, staged to keep; `bytes` is
    /// then empty.
    pub video: Option<crate::media_store::Staged>,
}

impl Attachment {
    pub(crate) fn size(&self) -> u64 {
        match &self.video {
            Some(staged) => staged.meta().size,
            None => self.bytes.len() as u64,
        }
    }
}

/// A marked send, checked: what the owner's message keeps, and the block
/// the agent's prompt carries.
pub(super) struct Marked {
    marked: Vec<wire::BlobRef>,
    pending: crate::marks::Pending,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AttachmentKind {
    Photo,
    Voice,
    Document,
    Video,
}

impl Hub {
    /// Checks a marked send against what the chat shows: every marked photo
    /// or video is a kept copy this chat showed, live or in a history copy,
    /// and when the server still holds the replied-to message, at least one
    /// is on it (a reply's photos and videos are messages of their own). Then
    /// words the block for the agent.
    pub(super) fn marked(&self, state: &State, input: &OwnerInput) -> Result<Marked> {
        use crate::marks;
        ensure!(input.page.is_none(), "A page sends text alone");
        let target = input
            .reply_to
            .as_deref()
            .filter(|target| !target.contains('~'))
            .context("Marks reply to a photo, video, or album")?;
        let held = state.message(&input.topic, target);
        let ids = marks::order(&input.marks);
        let media = self.media();
        let mut known = HashMap::new();
        let mut marked = Vec::new();
        for id in &ids {
            let meta = media.meta(id).context(
                "That photo, video, or audio file is no longer kept; it cannot be marked",
            )?;
            let kind = match meta.mime.split('/').next() {
                Some("image") => marks::MediaKind::Photo,
                Some("video") => marks::MediaKind::Video,
                Some("audio") => marks::MediaKind::Audio,
                _ => bail!("Only photos, videos, and audio files take marks"),
            };
            ensure!(
                media.shown_in(id, input.topic.as_deref()),
                "A mark names media this chat did not show"
            );
            known.insert(
                id.clone(),
                marks::Media {
                    kind,
                    width: meta.width,
                    height: meta.height,
                    duration_ms: meta.duration_ms,
                },
            );
            marked.push(
                media
                    .blob_ref(id)
                    .context("That photo or video is no longer kept")?,
            );
        }
        if let Some(message) = held {
            ensure!(
                ids.iter()
                    .any(|id| message.blobs.iter().any(|blob| blob.id == *id)),
                "Marks name media of the message they reply to"
            );
        }
        ensure!(
            input.attachments.iter().all(|attachment| {
                attachment.kind == AttachmentKind::Voice
                    || (attachment.kind == AttachmentKind::Photo
                        && matches!(attachment.mime.as_str(), "image/jpeg" | "image/png"))
            }),
            "Only the marked pictures, JPEG or PNG, and spoken notes go with marks"
        );
        let (clips, photos): (Vec<&Attachment>, Vec<&Attachment>) = input
            .attachments
            .iter()
            .partition(|attachment| attachment.kind == AttachmentKind::Voice);
        ensure!(photos.len() <= 10, "At most ten marked pictures");
        let total: usize = photos.iter().map(|attachment| attachment.bytes.len()).sum();
        ensure!(
            total <= 16 * 1024 * 1024,
            "The marked pictures exceed 16 MiB in all"
        );
        if !clips.is_empty() {
            use crate::spoken::{GRACE_SECONDS, SPOKEN_TOTAL_BYTES};
            ensure!(
                self.transcription.load(Ordering::Relaxed),
                "Voice marks need [transcription] in the Vendetta config"
            );
            let mut spoken = HashSet::new();
            let mut message = 0;
            for clip in &clips {
                match clip.marks.as_slice() {
                    [] => message += 1,
                    [number] => {
                        ensure!(
                            input.marks.iter().any(|mark| mark.number == *number),
                            "A spoken note names a mark the send does not have"
                        );
                        ensure!(spoken.insert(*number), "At most one spoken note per mark");
                    }
                    _ => bail!("A spoken note belongs to one mark"),
                }
            }
            ensure!(message <= 1, "At most one spoken message");
            ensure!(
                message == 0 || input.text.is_none(),
                "A spoken message stands in place of text"
            );
            // Measured by the server as each recording arrived, never as declared.
            ensure!(
                clips
                    .iter()
                    .all(|clip| clip.duration.is_some_and(|seconds| seconds > 0)),
                "Spoken notes have no measured length"
            );
            let seconds: u32 = clips.iter().map(|clip| clip.duration.unwrap_or(0)).sum();
            // Measuring stops just past what Vendetta transcribes of one recording.
            ensure!(
                clips.iter().all(|clip| clip
                    .duration
                    .is_some_and(|seconds| seconds <= vendetta_transcription::MAX_AUDIO_SECONDS)),
                "A spoken note runs past {}, more than Vendetta transcribes. Nothing was sent: record less, then send it again.",
                crate::spoken::clock(vendetta_transcription::MAX_AUDIO_SECONDS)
            );
            let limit = self.voice_max_seconds.load(Ordering::Relaxed);
            ensure!(
                seconds <= limit + GRACE_SECONDS,
                "The voice in this marked message runs {}; one send takes at most {}. Nothing was sent: record less, then send it again.",
                crate::spoken::clock(seconds),
                crate::spoken::clock(limit)
            );
            let bytes: usize = clips.iter().map(|clip| clip.bytes.len()).sum();
            ensure!(
                bytes <= SPOKEN_TOTAL_BYTES,
                "Spoken notes exceed {} MiB in all",
                SPOKEN_TOTAL_BYTES >> 20
            );
        }
        let pictures: Vec<Vec<u32>> = photos
            .iter()
            .map(|attachment| attachment.marks.clone())
            .collect();
        let sandbox = input
            .topic
            .as_ref()
            .is_some_and(|topic| state.sandboxes.contains_key(topic));
        // Each track a cue mark names, read from its kept copy.
        let mut tracks = marks::Tracks::new();
        let mut kept_tracks: Vec<(String, crate::media_store::Track)> = Vec::new();
        for mark in input.marks.iter().filter(|mark| marks::is_cue_mark(mark)) {
            let Some(id) = mark.track.clone() else {
                continue;
            };
            let key = (mark.blob.clone(), id.clone());
            if tracks.contains_key(&key) {
                continue;
            }
            let track = media
                .track_of(input.topic.as_deref(), &mark.blob, &id)
                .context("A cue mark names a track that video did not show")?;
            let cues = media
                .read_track(&id)
                .and_then(|text| vendetta_media::subtitles::read_normalized(&text).ok())
                .context("That subtitle track is no longer kept; it cannot be marked")?;
            let pinned = match media.path(&id) {
                Some(path) if !sandbox => format!("{} {}", path.display(), marks::TRACK_COPY),
                _ => format!("kept by Vendetta, not readable in your sandbox ({id})"),
            };
            tracks.insert(
                key,
                marks::Track {
                    id,
                    video: mark.blob.clone(),
                    file_name: track.file_name.clone(),
                    role: track.role,
                    label: track.label.clone(),
                    cues,
                    sent_from: track.source.display().to_string(),
                    pinned,
                },
            );
            kept_tracks.push((mark.blob.clone(), track));
        }
        // A marked video lists the tracks its marks name.
        for reference in &mut marked {
            let named: Vec<crate::media_store::Track> = kept_tracks
                .iter()
                .filter(|(video, _)| *video == reference.id)
                .map(|(_, track)| track.clone())
                .collect();
            reference.subtitles = media.subtitles(&named);
        }
        let spoken: Vec<u32> = input
            .attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Voice)
            .filter_map(|attachment| match attachment.marks.as_slice() {
                [number] => Some(*number),
                _ => None,
            })
            .collect();
        marks::validate(&input.marks, &pictures, &known, &tracks, &spoken)?;
        let items: Vec<marks::Item> = ids
            .iter()
            .zip(&marked)
            .map(|(id, reference)| {
                let meta = media.meta(id).expect("checked above");
                let sent_from = match media.source(id, input.topic.as_deref()) {
                    Some(path) => path.display().to_string(),
                    None if meta.owner => "the owner".into(),
                    None => "not recorded (a tool result or your project sandbox)".into(),
                };
                let pinned = match media.path(id) {
                    Some(path) if !sandbox => {
                        format!("{} {}", path.display(), marks::witnessed(known[id].kind))
                    }
                    _ => format!("kept by Vendetta, not readable in your sandbox ({id})"),
                };
                marks::Item {
                    id: id.clone(),
                    media: known[id].clone(),
                    name: reference.file_name.clone().unwrap_or_else(|| {
                        format!(
                            "{}.{}",
                            known[id].kind.word().to_lowercase(),
                            meta.mime.rsplit('/').next().unwrap_or("bin")
                        )
                    }),
                    sent_from,
                    pinned,
                    tracks: input
                        .marks
                        .iter()
                        .filter(|mark| mark.blob == *id)
                        .filter_map(|mark| tracks.get(&(id.clone(), mark.track.clone()?)))
                        .fold(Vec::new(), |mut found: Vec<marks::Track>, track| {
                            if !found.iter().any(|known| known.id == track.id) {
                                found.push(track.clone());
                            }
                            found
                        }),
                }
            })
            .collect();
        ensure!(
            marks::render(&input.marks, &items, &pictures, &marks::Voice::default()).len()
                <= marks::MAX_TYPED_BLOCK,
            "Too much for one message; send fewer marks."
        );
        Ok(Marked {
            pending: marks::Pending {
                marks: input.marks.clone(),
                items,
                pictures,
                clips: Vec::new(),
                heard: None,
            },
            marked,
        })
    }

    /// Keeps an owner's attachment as its chat shows it: a photo pinned like
    /// the agent's, so it can be marked later (`pin`), else a blob of its own.
    pub(super) fn keep_owner_attachment(
        &self,
        state: &mut State,
        id: u64,
        index: usize,
        attachment: Attachment,
        topic: &Option<String>,
        pin: bool,
    ) -> Result<wire::BlobRef> {
        if let Some(staged) = attachment.video {
            let mut media = self.media();
            let id = media.commit(staged, topic.as_deref())?;
            return media.blob_ref(&id).context("The video was not kept");
        }
        if attachment.kind == AttachmentKind::Photo && pin {
            let image = vendetta_media::Image::from_bytes(attachment.bytes)?;
            let mut media = self.media();
            let id = media.pin_image(&image, attachment.file_name, topic.as_deref(), true)?;
            return media.blob_ref(&id).context("The photo was not kept");
        }
        if attachment.kind == AttachmentKind::Voice {
            return self.keep_clip(&attachment, topic.as_deref());
        }
        let blob = format!("b{id}x{index}");
        let reference = wire::BlobRef {
            id: blob.clone(),
            mime: attachment.mime.clone(),
            size: attachment.bytes.len() as u32,
            width: None,
            height: None,
            file_name: attachment.file_name.clone(),
            duration: attachment.duration,
            subtitles: Vec::new(),
            duration_ms: None,
            frame_rate: None,
        };
        state.add_blob(
            blob,
            Blob {
                bytes: Arc::new(attachment.bytes),
                mime: attachment.mime,
                owner: true,
                topic: topic.clone(),
                file_name: attachment.file_name,
                duration: attachment.duration,
            },
        )?;
        Ok(reference)
    }

    /// Keeps an owner's voice recording with the chat's other media, so it
    /// replays as long as they show.
    fn keep_clip(&self, clip: &Attachment, topic: Option<&str>) -> Result<wire::BlobRef> {
        let mut media = self.media();
        let id = media.pin_clip(
            &clip.bytes,
            &clip.mime,
            clip.file_name.clone(),
            clip.duration,
            topic,
        )?;
        let mut reference = media
            .blob_ref(&id)
            .context("The voice recording was not kept")?;
        // A voice note's length is its seconds, as the apps show it.
        reference.duration = clip.duration;
        reference.duration_ms = None;
        Ok(reference)
    }

    /// As [`Self::submit_reply`], for a message that replies to no row of the log.
    #[cfg(test)]
    pub(crate) fn submit(&self, input: OwnerInput) -> Result<String> {
        self.submit_reply(input, None)
    }

    /// Records owner input as a message and queues its router updates. Returns the owner message ID
    /// shown to every device. `row`: the one of the message log that `reply_to` names.
    pub(crate) fn submit_reply(
        &self,
        mut input: OwnerInput,
        row: Option<wire::Message>,
    ) -> Result<String> {
        let mut state = self.lock();
        // Two connections may bring one send at once: the first runs it.
        if let Some(
            ledger::Outcome::Sent { message, .. } | ledger::Outcome::Queued { message, .. },
        ) = (input.device.as_deref()).and_then(|device| state.command(device, &input.client_id))
        {
            return Ok(message);
        }
        let destination = state
            .destination(input.topic.as_deref())
            .context("Unknown or deleted app topic")?;
        ensure!(
            input.text.is_some()
                || !input.attachments.is_empty()
                || !input.marks.is_empty()
                || input.page_marks.is_some(),
            "Empty message"
        );
        ensure!(
            input.page_marks.is_none()
                || (input.marks.is_empty()
                    && input.attachments.is_empty()
                    && input.page.is_none()
                    && input.reply_to.is_none()),
            "Page marks are sent with text alone"
        );
        let marked = if input.marks.is_empty() {
            ensure!(
                input
                    .attachments
                    .iter()
                    .all(|attachment| attachment.marks.is_empty()),
                "Marked pictures come with their marks"
            );
            None
        } else {
            Some(self.marked(&state, &input)?)
        };
        // A marked send's pictures and recordings are counted with its marks.
        ensure!(
            marked.is_some() || input.attachments.len() <= 10,
            "At most ten attachments"
        );
        let voice = input
            .attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Voice)
            .count();
        ensure!(
            voice == 0
                || marked.is_some()
                || (input.attachments.len() == 1 && input.text.is_none()),
            "A voice note must be sent on its own"
        );
        if let Some(text) = &input.text {
            ensure!(
                !text.trim().is_empty() && text.len() <= 64 * 1024 && !text.contains('\0'),
                "Invalid message text"
            );
        }
        // A page sends text alone; the agent learns which page and file.
        let page = match &input.page {
            Some(blob) => {
                ensure!(
                    input.text.is_some()
                        && input.attachments.is_empty()
                        && input.reply_to.is_none(),
                    "A page sends text alone"
                );
                let page = page_name(blob).context("That is not a page")?;
                let (_, path) = page_file(&state.pages, page)?;
                let info = state
                    .page_info(page)
                    .context("That page is no longer in the pages folder")?;
                state.check_shown(input.topic.as_deref(), page)?;
                let place = state.page_place(input.topic.as_deref(), page, &path);
                Some((info.title, place))
            }
            None => None,
        };
        // A reply to an item resolves against the plan the chat shows now.
        let progress_item = match &input.progress_item {
            Some(target) => {
                ensure!(
                    input.reply_to.is_none() && marked.is_none() && input.page_marks.is_none(),
                    "Reply to one message or Progress item at a time"
                );
                const GONE: &str = "That Progress item is no longer in the plan";
                let progress = input
                    .topic
                    .as_ref()
                    .and_then(|topic| state.progress.get(topic))
                    .filter(|progress| progress.id == target.plan)
                    .context(GONE)?;
                let reply =
                    crate::router::progress::reply_item(progress, &target.item).context(GONE)?;
                Some((
                    wire::ProgressItemRef {
                        plan: target.plan.clone(),
                        item: target.item.clone(),
                        text: reply.text.clone(),
                    },
                    reply,
                ))
            }
            None => None,
        };
        // Replies resolve to exact messages in the same topic: a question
        // prompt takes the reply as its answer, a single attachment goes with it,
        // and a text message is quoted. Clients show each response of a running
        // turn as its own message, `{id}~{index}`.
        let mut reply_to = None;
        let mut reply_photo = None;
        let mut reply_document = None;
        let mut reply_voice = None;
        let mut reply_text = None;
        if let Some(target) = input.reply_to.as_ref().filter(|_| marked.is_none()) {
            const GONE: &str = "The replied-to message is no longer available";
            let (id, response) = match target.split_once('~') {
                Some((id, index)) => (id, Some(index.parse::<usize>().ok().context(GONE)?)),
                None => (target.as_str(), None),
            };
            let message = match row {
                Some(row) => row,
                None => state.message(&input.topic, id).context(GONE)?.clone(),
            };
            let question = message.from == Sender::Agent
                && (message.reply_prompt
                    || message.format == TextFormat::Question
                    || message.buttons.iter().flatten().any(|button| {
                        button.data.starts_with("q:") || button.data.starts_with("w:")
                    }));
            if let Some(index) = response {
                let text = message
                    .responses
                    .get(index)
                    .filter(|_| {
                        message.from == Sender::Agent && message.format == TextFormat::Progress
                    })
                    .context(GONE)?;
                reply_text = Some(crate::ReplyText {
                    // The agent reads the line, not the key of its call.
                    text: vendetta_kit::live_edits::split(text).0.into_owned(),
                    owner: false,
                });
            } else if question {
                reply_to = Some(target.clone());
            } else if message.kind == Kind::Text && !message.text.trim().is_empty() {
                reply_text = Some(crate::ReplyText {
                    text: message.text.clone(),
                    owner: message.from == Sender::Owner,
                });
            }
            // Only a single attachment can be replied to, not an album.
            if let [blob] = message.blobs.as_slice() {
                let caption = Some(message.text.clone()).filter(|text| !text.is_empty());
                let size = Some(u64::from(blob.size));
                match message.kind {
                    Kind::Image => {
                        reply_photo = Some(crate::ReplyPhoto {
                            photo: RemotePhoto {
                                id: blob.id.clone(),
                                unique_id: blob.id.clone(),
                                size,
                            },
                            caption,
                        })
                    }
                    Kind::Document => {
                        reply_document = Some(crate::ReplyDocument {
                            document: RemoteDocument {
                                id: blob.id.clone(),
                                unique_id: blob.id.clone(),
                                size,
                                file_name: blob.file_name.clone(),
                                mime_type: Some(blob.mime.clone()),
                                // An uploaded document is a kept file.
                                kept: crate::media_store::is_pinned(&blob.id),
                                video: false,
                            },
                            caption,
                        })
                    }
                    Kind::Voice if message.from == Sender::Owner => {
                        reply_voice = Some(RemoteVoice {
                            id: blob.id.clone(),
                            unique_id: blob.id.clone(),
                            size,
                            duration: blob.duration.unwrap_or(0),
                        })
                    }
                    _ => {}
                }
            }
        }
        // A marked send's recordings go with its marks, for the router to
        // transcribe; they are never sent as voice notes.
        let clips: Vec<Attachment> = if marked.is_some() {
            let (clips, pictures) = std::mem::take(&mut input.attachments)
                .into_iter()
                .partition(|attachment| attachment.kind == AttachmentKind::Voice);
            input.attachments = pictures;
            clips
        } else {
            Vec::new()
        };
        let mut marked = marked;
        let id = state.next_id();
        let ts = crate::app_devices::now_ms();
        let mut spoken = Vec::new();
        for clip in clips {
            let mark = clip.marks.first().copied();
            let reference = self.keep_clip(&clip, input.topic.as_deref())?;
            let blob = reference.id.clone();
            let size = clip.bytes.len() as u64;
            spoken.push(wire::Spoken {
                mark,
                blob: Some(reference),
                transcript: None,
            });
            if let Some(marked) = &mut marked {
                marked.pending.clips.push(crate::marks::Clip {
                    mark,
                    voice: RemoteVoice {
                        id: blob.clone(),
                        unique_id: blob,
                        size: Some(size),
                        duration: clip.duration.unwrap_or(0),
                    },
                });
            }
        }
        let group = (input.attachments.len() > 1).then(|| format!("m{id}"));
        let attachment_count = input.attachments.len();
        let mut updates = Vec::new();
        let mut blobs = Vec::new();
        for (index, attachment) in input.attachments.into_iter().enumerate() {
            let size = attachment.size();
            let kind = attachment.kind;
            let kept_upload = attachment.video.is_some();
            let duration = attachment.duration;
            let reference = self.keep_owner_attachment(
                &mut state,
                id,
                index,
                attachment,
                &input.topic,
                marked.is_none(),
            )?;
            let blob = reference.id.clone();
            blobs.push((kind, reference.clone()));
            let mut update = incoming(destination.clone());
            match kind {
                AttachmentKind::Photo => {
                    update.photo = Some(RemotePhoto {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                    })
                }
                AttachmentKind::Document | AttachmentKind::Video => {
                    update.document = Some(RemoteDocument {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                        file_name: reference.file_name.clone(),
                        mime_type: Some(reference.mime.clone()),
                        kept: kept_upload,
                        video: kind == AttachmentKind::Video,
                    })
                }
                AttachmentKind::Voice => {
                    update.voice = Some(RemoteVoice {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                        duration: duration.unwrap_or(0),
                    })
                }
            }
            update.media_group_id = group.clone();
            // Every member is queued here at once: nothing more will arrive.
            update.album_size = group.as_ref().map(|_| attachment_count);
            updates.push(update);
        }
        if updates.is_empty() {
            updates.push(incoming(destination.clone()));
        }
        let message_id = id.to_string();
        for (index, update) in updates.iter_mut().enumerate() {
            // Album members after the first get their own exact message IDs.
            update.message_id = Some(if index == 0 {
                message_id.clone()
            } else {
                format!("{message_id}{index:02}")
            });
            update.sequence = state.next_id() as i64;
        }
        let id = &input.client_id;
        // One that long is no other device's too.
        let own =
            id.len() >= 32 && vendetta_protocol::rpc::conversation::SendMessage::is_request(id);
        let first = &mut updates[0];
        first.request = own.then(|| id.clone());
        first.text = match (&page, &input.text, &input.page_marks) {
            (_, text, Some(marked)) => {
                Some(crate::page_marks::prompt(text.as_deref(), &marked.block))
            }
            (Some((title, place)), Some(text), None) => Some(page_prompt(title, place, text)),
            _ => input.text.clone(),
        };
        first.reply_to = reply_to;
        first.reply_photo = reply_photo;
        first.reply_document = reply_document;
        first.reply_voice = reply_voice;
        first.reply_text = reply_text;
        first.reply_item = progress_item.as_ref().map(|(_, reply)| reply.clone());
        first.marks = marked.as_ref().map(|marked| marked.pending.clone());
        first.preamble = input.preamble;
        first.postscript = input.postscript;
        let kind = match blobs.as_slice() {
            // Marked pictures go to the agent; the message shows the marks.
            _ if marked.is_some() => Kind::Text,
            [] => Kind::Text,
            [(AttachmentKind::Photo, _)] => Kind::Image,
            [(AttachmentKind::Voice, _)] => Kind::Voice,
            [(AttachmentKind::Document, _)] => Kind::Document,
            [(AttachmentKind::Video, _)] => Kind::Video,
            _ => Kind::Album,
        };
        let mut message = wire::Message::new(
            message_id.clone(),
            input.topic,
            Sender::Owner,
            ts,
            kind,
            input.text.unwrap_or_default(),
        );
        if let Some(marked) = marked {
            message.marks = input.marks;
            message.marked = marked.marked;
            message.spoken = spoken;
            // A spoken send's key comes with its transcripts, once it went.
            if marked.pending.clips.is_empty() {
                message
                    .same
                    .push(crate::marks::key(&marked.pending.block()));
            }
        } else {
            message.blobs = blobs.into_iter().map(|(_, blob)| blob).collect();
        }
        if let Some(marked) = input.page_marks {
            message.same.push(crate::page_marks::key(&marked.block));
            message.page_marks = marked.shown;
        }
        // Saved before it goes on: the same send again is answered with it
        // while it waits for the router, and once the router has taken it.
        if let Some(device) = &input.device {
            let before = state.command(device, &input.client_id);
            state.record_command(
                device,
                &input.client_id,
                ledger::Outcome::Queued {
                    message: message_id.clone(),
                    sequence: updates.last().map_or(0, |update| update.sequence),
                    topic: message.topic.clone(),
                },
            )?;
            if let Some(ledger::Outcome::Lost { message: lost, .. }) = before {
                state.note_again(lost, &message_id);
            }
        }
        message.client_id = Some(input.client_id);
        message.reply_to = input.reply_to;
        message.progress_item = progress_item.map(|(shown, _)| shown);
        message.page = page.map(|(title, _)| title);
        state.push_message(message);
        state.incoming.extend(updates);
        drop(state);
        self.input_queued();
        Ok(message_id)
    }

    /// Queue an authenticated button press on an exact agent message. A
    /// secret request's save names the vault the owner saw picked; an ask's
    /// choice carries what the owner typed, which goes nowhere but the press.
    pub(crate) fn press(
        &self,
        connection: u64,
        topic: Option<String>,
        message: &str,
        data: &str,
        vault: Option<&str>,
        value: Option<wire::SecretText>,
    ) -> Result<()> {
        let mut state = self.lock();
        let destination = state
            .destination(topic.as_deref())
            .context("Unknown or deleted app topic")?;
        let waits = data == crate::SEND_NOW || data == crate::CANCEL_WAITING;
        let followed = state.followed(&topic, message);
        if let Some(held) = followed.filter(|_| waits) {
            ensure!(
                data != crate::CANCEL_WAITING || held.cancellable,
                "It waits in the agent's own input, and Vendetta can't take it back."
            );
            press_on(&mut state, connection, destination, message, data, None);
            drop(state);
            self.input_queued();
            return Ok(());
        }
        let Some(target) = state.message(&topic, message) else {
            // Shown before Vendetta restarted, which forgot it: its card says
            // so on every device, and the press fails with why.
            ensure!(
                state.issued(message).is_some(),
                "The message is no longer available"
            );
            let mut frame =
                serde_json::json!({"type": "buttons_cleared", "topic": topic, "id": message});
            let answerable =
                wire::Answerable::no_longer(wire::UnanswerableReason::VendettaRestarted);
            if !waits {
                frame["answerable"] = serde_json::to_value(&answerable)?;
            }
            state.emit(frame);
            drop(state);
            self.changed.notify_all();
            ensure!(!waits, NOT_FOLLOWED);
            anyhow::bail!(vendetta_chat_router::app_wire::unanswerable_notice(
                &answerable
            ));
        };
        // Send now and Cancel, on the owner's message while it waits for the agent.
        let send_now = data == crate::SEND_NOW;
        let cancel = data == crate::CANCEL_WAITING;
        ensure!(
            if send_now || cancel {
                target.from == Sender::Owner
                    && target.receipt == Some(wire::Receipt::Waiting)
                    && (!cancel || target.cancellable)
            } else {
                target.offers(data)
            },
            if send_now || cancel {
                "That message is no longer waiting"
            } else {
                "That choice is no longer offered"
            }
        );
        let data = match target.secret.as_ref().and_then(|secret| {
            let save = secret.save.as_ref()?;
            secret
                .choices
                .iter()
                .any(|choice| choice.data == data)
                .then_some(save)
        }) {
            Some(save) => {
                let picked = vault.context("Pick the vault to save it to")?;
                let index = save
                    .vaults
                    .iter()
                    .position(|offered| offered.id == picked)
                    .context("That vault is no longer offered")?;
                format!("{data}:{index}")
            }
            None => data.to_owned(),
        };
        let data = data.as_str();
        let asks = target.secret.as_ref().is_some_and(|secret| {
            secret.ask.is_some() && secret.choices.iter().any(|choice| choice.data == data)
        });
        // Why a plan is rejected or an approval is denied: optional, and with nothing else.
        let rejects = (data.ends_with(":reject")
            && target
                .approval
                .as_ref()
                .is_some_and(|approval| approval.plan))
            || (target.deny_words && data.ends_with(":deny"));
        let value = match value {
            Some(words) if rejects => {
                ensure!(
                    words.0.chars().count() <= vendetta_protocol::relayed::MAX_PLAN_WORDS,
                    "What you wrote is too long"
                );
                (!words.0.trim().is_empty())
                    .then(|| vendetta_protocol::secrets::SecretValue::new(words.0))
            }
            Some(_) if !asks => anyhow::bail!("Only an ask's choice takes a value"),
            Some(value) => {
                ensure!(!value.0.is_empty(), "Type the value first");
                ensure!(
                    value.0.len() <= vendetta_protocol::secrets::MAX_VALUE,
                    "The value is too long"
                );
                Some(vendetta_protocol::secrets::SecretValue::new(value.0))
            }
            None if asks => anyhow::bail!("Type the value first"),
            None => None,
        };
        press_on(&mut state, connection, destination, message, data, value);
        drop(state);
        self.input_queued();
        Ok(())
    }
}

/// Why Send now or Cancel did nothing to a message nobody follows any more.
const NOT_FOLLOWED: &str = "Vendetta no longer follows this message, so it can't be cancelled or sent sooner. It may still be delivered.";

impl Hub {
    /// Delete of a chat whose computer is not known, which the router deletes if it is over;
    /// false when it is not.
    pub(crate) fn delete_over(&self, connection: u64, topic: &str) -> Result<bool> {
        let mut state = self.lock();
        if !state.ended.contains_key(topic) {
            return Ok(false);
        }
        let meta = state.topic(topic).context("That chat is gone")?;
        let destination = Destination {
            channel: CHANNEL.into(),
            thread: Some(meta.id.clone()),
            group: meta.group.clone(),
        };
        press_on(
            &mut state,
            connection,
            destination,
            "",
            crate::DELETE_OVER,
            None,
        );
        drop(state);
        self.input_queued();
        Ok(true)
    }
}

impl Hub {
    /// The owner stops the agent of the chat `topic`: what was sent there before is not sent
    /// on, whether a router took it or not.
    pub(crate) fn stop_waiting(&self, connection: u64, topic: &str) {
        let mut state = self.lock();
        let Some(destination) = state.destination(Some(topic)) else {
            return;
        };
        press_on(
            &mut state,
            connection,
            destination,
            "",
            crate::STOP_WAITING,
            None,
        );
        drop(state);
        self.input_queued();
    }
}

/// Queues a press for the router, answered on `connection`.
fn press_on(
    state: &mut State,
    connection: u64,
    destination: Destination,
    message: &str,
    data: &str,
    value: Option<vendetta_protocol::secrets::SecretValue>,
) {
    let id = state.register_callback(connection);
    let mut update = incoming(destination);
    update.secret_value = value;
    update.sequence = state.next_id() as i64;
    update.callback = Some(crate::Callback {
        id,
        data: data.into(),
        message_id: message.into(),
    });
    state.incoming.push_back(update);
}

pub(super) fn incoming(destination: Destination) -> crate::Incoming {
    crate::Incoming {
        authorized: true,
        ..crate::Incoming::new(destination)
    }
}

/// A voice recording's length in whole seconds, rounded up, measured by
/// decoding it within bounds.
pub(crate) fn measure_voice(bytes: &[u8], stop: &AtomicBool) -> Result<u32> {
    let audio = vendetta_transcription::Audio::from_bytes(bytes.to_vec())?;
    let seconds = audio
        .seconds(stop, Instant::now() + Duration::from_secs(60))
        .map_err(
            |error| match error.downcast::<vendetta_transcription::FfmpegUnusable>() {
                // The fix is on a host, not in the recording: say which.
                Ok(unusable) => anyhow::anyhow!(unusable.on(&this_host())),
                Err(error) => error.context("The voice recording could not be measured"),
            },
        )?;
    Ok((seconds.ceil() as u32).max(1))
}

/// This host as the owner knows it: the coordinator, or the worker, by name.
fn this_host() -> String {
    let name = vendetta_protocol_rt::programs::host_name();
    if crate::app_server::coordinator::own_app() {
        format!("the coordinator ({name})")
    } else {
        name
    }
}

pub(crate) fn validate_upload(kind: AttachmentKind, mime: &str, bytes: &[u8]) -> Result<()> {
    match kind {
        AttachmentKind::Photo => {
            ensure!(
                bytes.len() <= vendetta_media::MAX_IMAGE_BYTES,
                "Photos must be at most 8 MiB"
            );
            vendetta_media::Image::from_bytes(bytes.to_vec())
                .map(|_| ())
                .context("Photos must be JPEG, PNG, or WebP")
        }
        AttachmentKind::Voice => {
            vendetta_transcription::Audio::from_bytes(bytes.to_vec()).map(|_| ())
        }
        AttachmentKind::Video => bail!("A video is uploaded first"),
        AttachmentKind::Document => {
            ensure!(
                !bytes.is_empty() && bytes.len() <= vendetta_media::MAX_DOCUMENT_BYTES,
                "Documents must be at most 20 MiB"
            );
            ensure!(
                mime.len() <= 128 && !mime.chars().any(char::is_control),
                "Invalid document type"
            );
            Ok(())
        }
    }
}
