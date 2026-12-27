//! Outbound Telegram message queue, media attachment extraction, and rate-limited delivery.

use crate::telegram_io::{
    OutboundFile, RecentMessages, ReplyTarget, send_audio, send_chunk, send_document,
    send_media_group, send_photo, send_video,
};
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::{BTreeSet, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};
use vendetta_media::Image;
use vendetta_protocol::{
    AgentInfo, MessageImage,
    rpc::{agents::HistoryListing, conversation::AgentMessage},
};
use vendetta_protocol_rt::Heartbeat;
use vendetta_telegram_bot::{
    api::{self, BotClient, MAX_REPLY_FILE_BYTES},
    render::{Chunk, MAX_UNITS, render_plain},
};

pub(super) struct PendingSend {
    pub(super) chat_id: i64,
    pub(super) thread_id: Option<i64>,
    pub(super) reply_to_message_id: Option<i64>,
    pub(super) payload: OutboundPayload,
    pub(super) next_attempt_at: Instant,
}

pub(super) enum OutboundPayload {
    Chunk(Chunk),
    Photo(Image),
    MediaGroup(Vec<Image>),
    Video {
        bytes: Vec<u8>,
        name: String,
        mime: String,
        caption: Option<String>,
    },
    Audio {
        bytes: Vec<u8>,
        name: String,
        mime: String,
        caption: Option<String>,
    },
    Document {
        bytes: Vec<u8>,
        name: String,
        mime: String,
        caption: Option<String>,
        disable_content_type_detection: bool,
    },
}

pub(super) fn enqueue_plain(
    queue: &mut VecDeque<PendingSend>,
    chat_id: i64,
    thread_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    text: &str,
) {
    let chunks = render_plain(text, MAX_UNITS);
    enqueue_chunks(queue, chat_id, thread_id, reply_to_message_id, chunks);
}

pub(super) fn enqueue_chunks(
    queue: &mut VecDeque<PendingSend>,
    chat_id: i64,
    thread_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    chunks: Vec<Chunk>,
) {
    let now = Instant::now();
    let mut first = true;
    for chunk in chunks {
        if chunk.text.trim().is_empty() {
            continue;
        }
        let rid = if first {
            first = false;
            reply_to_message_id
        } else {
            None
        };
        queue.push_back(PendingSend {
            chat_id,
            thread_id,
            reply_to_message_id: rid,
            payload: OutboundPayload::Chunk(chunk),
            next_attempt_at: now,
        });
    }
}

/// Where the files an agent's reply names are.
#[derive(Clone, Copy)]
pub(super) enum Files<'a> {
    /// On this computer, relative ones in the agent's working directory.
    Here(&'a Path),
    /// In its project's sandbox, which they never leave.
    Sandbox,
    /// On another computer, whose worker sends the images.
    Away,
}

impl<'a> Files<'a> {
    pub(super) fn of_agent(agent: &'a AgentInfo) -> Self {
        let away = agent.worker.is_some() || agent.shared.is_some();
        Self::at(agent.sandbox.is_some(), away, &agent.cwd)
    }

    pub(super) fn of_listing(entry: &'a HistoryListing) -> Self {
        let away = entry.worker.is_some() || entry.shared.is_some();
        Self::at(entry.sandbox.is_some(), away, Path::new(&entry.entry.cwd))
    }

    fn at(sandboxed: bool, away: bool, cwd: &'a Path) -> Self {
        match (sandboxed, away) {
            (true, _) => Self::Sandbox,
            (_, true) => Self::Away,
            _ => Self::Here(cwd),
        }
    }
}

/// Enqueues a final reply's own images, and the local images, videos, audio, and files it links
/// (per the `vendetta` skill's Markdown rules), read against `local_root` for `local://` ones.
/// What can't be attached is said in a short note. Whether it enqueued anything.
pub(super) fn enqueue_reply_media(
    queue: &mut VecDeque<PendingSend>,
    to: ReplyTarget,
    message: &AgentMessage,
    files: Files<'_>,
    local_root: Option<&Path>,
) -> bool {
    use vendetta_media::video::{Linked, MAX_AUDIO, MAX_VIDEOS};
    let body = &message.text;
    // Past ten, the harness says in the reply itself that they are left out.
    let image_links: Vec<(bool, std::path::PathBuf)> =
        vendetta_media::image_references_within(body)
            .0
            .iter()
            .filter_map(|target| vendetta_media::image_reference_path(target).ok()?)
            .collect();
    let links = vendetta_media::video::media_references(body);
    let links_files = links
        .iter()
        .any(|link| vendetta_media::video::media_reference_path(&link.target).is_some());
    let mut notes: Vec<String> = Vec::new();
    let agent_cwd = match files {
        Files::Here(cwd) => cwd,
        Files::Sandbox => {
            if !message.images.is_empty() || !image_links.is_empty() || links_files {
                enqueue_note(
                    queue,
                    to,
                    "Images and files stay in the project sandbox and were not attached.",
                );
                return true;
            }
            return false;
        }
        Files::Away => {
            if links_files {
                notes
                    .push("Linked files are on another computer and were not attached.".to_owned());
            }
            if message.images_error.is_some() {
                notes.push("Couldn't attach the linked images: unreadable".to_owned());
            }
            Path::new("")
        }
    };
    let here = matches!(files, Files::Here(_));
    let queued = queue.len();
    let push = |queue: &mut VecDeque<PendingSend>, payload| {
        queue.push_back(PendingSend {
            chat_id: to.chat_id,
            thread_id: to.thread_id,
            reply_to_message_id: to.reply_to_message_id,
            payload,
            next_attempt_at: Instant::now(),
        });
    };

    let resolve = |path: std::path::PathBuf| -> Option<std::path::PathBuf> {
        if path.is_absolute() {
            Some(vendetta_media::video::normalize_path(&path))
        } else if agent_cwd.is_absolute() {
            Some(vendetta_media::video::normalize_path(&agent_cwd.join(path)))
        } else {
            None
        }
    };

    // 1. Images: its own, then the linked ones (`![alt](path)` or `[label](image.png)`).
    let own = message.images.iter().map(|image| {
        let name = std::path::PathBuf::from("an image");
        (name, decoded(image))
    });
    let mut seen_images = HashSet::new();
    let linked = image_links
        .into_iter()
        .filter(|_| here)
        .filter_map(|(scoped, path)| {
            if scoped {
                let read = local_root
                    .context("The agent has no folder of its own")
                    .and_then(|root| Image::read_scoped(root, &path));
                return Some((path, read));
            }
            let path = resolve(path)?;
            seen_images
                .insert(path.clone())
                .then(|| (path.clone(), Image::read(&path)))
        });
    let mut photos = Vec::new();
    let mut documents = Vec::new();
    for (path, image) in own.chain(linked) {
        let image = image.and_then(|image| Ok(image.webp_photo()?.unwrap_or(image)));
        match image {
            Ok(image) if image.photo_compatible() => photos.push(image),
            Ok(image) => documents.push(image),
            Err(err) => {
                eprintln!(
                    "vendetta-telegram-group: skip unreadable reply image {}: {err:#}",
                    path.display()
                );
                let not_found = err.chain().any(|c| {
                    c.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                });
                notes.push(unreadable_attachment_note(&path, not_found));
            }
        }
    }
    while !photos.is_empty() {
        let rest = photos.split_off(photos.len().min(10));
        let mut album = std::mem::replace(&mut photos, rest);
        let payload = match album.len() {
            1 => OutboundPayload::Photo(album.remove(0)),
            _ => OutboundPayload::MediaGroup(album),
        };
        push(queue, payload);
    }
    for image in documents {
        push(
            queue,
            OutboundPayload::Document {
                name: format!("image.{}", image.extension()),
                mime: image.mime().to_owned(),
                bytes: image.bytes().to_vec(),
                caption: None,
                disable_content_type_detection: true,
            },
        );
    }

    // 2. Videos, audio, subtitles, and files (`[label](path)`).
    let mut seen_media = HashSet::new();
    let mut media_refs: Vec<(Linked, std::path::PathBuf, String)> = links
        .into_iter()
        .filter(|_| here)
        .filter_map(|reference| {
            let (kind, path) = vendetta_media::video::media_reference_path(&reference.target)?;
            let resolved = resolve(path)?;
            if !seen_media.insert((kind, resolved.clone())) {
                return None;
            }
            Some((kind, resolved, reference.label))
        })
        .collect();
    for (kind, most, what) in [
        (Linked::Video, MAX_VIDEOS, "videos"),
        (Linked::Audio, MAX_AUDIO, "audio files"),
        (
            Linked::Subtitles,
            vendetta_media::subtitles::MAX_LINKS,
            "subtitle files",
        ),
        (Linked::File, vendetta_media::file::MAX_FILES, "files"),
    ] {
        if media_refs.iter().filter(|(of, ..)| *of == kind).count() > most {
            media_refs.retain(|(of, ..)| *of != kind);
            notes.push(format!(
                "Couldn't attach the {what}: more than {most} linked"
            ));
        }
    }

    for (kind, path, label) in media_refs {
        let (bytes, mime) = match read_reply_media_file(kind, &path) {
            Ok(data) => data,
            Err(err) => {
                eprintln!(
                    "vendetta-telegram-group: skip unreadable reply file {}: {err}",
                    path.display()
                );
                let not_found = std::fs::symlink_metadata(&path)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                notes.push(unreadable_attachment_note(&path, not_found));
                continue;
            }
        };
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && n.len() <= 255 && !n.chars().any(char::is_control))
            .unwrap_or("attachment")
            .to_owned();
        let caption = Some(label).filter(|l| {
            !l.is_empty()
                && *l != name
                && l.encode_utf16().count() <= 1024
                && !l.chars().any(char::is_control)
        });
        let payload = match kind {
            Linked::Video => OutboundPayload::Video {
                bytes,
                name,
                mime: mime.to_owned(),
                caption,
            },
            Linked::Audio => OutboundPayload::Audio {
                bytes,
                name,
                mime: mime.to_owned(),
                caption,
            },
            Linked::File | Linked::Subtitles => OutboundPayload::Document {
                bytes,
                name,
                mime: mime.to_owned(),
                caption,
                disable_content_type_detection: false,
            },
        };
        push(queue, payload);
    }

    if !notes.is_empty() {
        enqueue_note(queue, to, &notes.join("\n"));
    }
    queue.len() > queued
}

fn enqueue_note(queue: &mut VecDeque<PendingSend>, to: ReplyTarget, note: &str) {
    enqueue_plain(
        queue,
        to.chat_id,
        to.thread_id,
        to.reply_to_message_id,
        note,
    );
}

/// An image a reply carries itself.
fn decoded(image: &MessageImage) -> Result<Image> {
    Image::from_bytes(STANDARD.decode(&image.data)?)
}

fn unreadable_attachment_note(path: &Path, not_found: bool) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.chars().any(char::is_control))
        .unwrap_or("file");
    let reason = if not_found {
        "file not found"
    } else {
        "unreadable file"
    };
    format!("Couldn't attach {name}: {reason}")
}

pub(super) fn read_reply_media_file(
    kind: vendetta_media::video::Linked,
    path: &Path,
) -> std::result::Result<(Vec<u8>, &'static str), vendetta_media::video::Refusal> {
    use std::io::Read;
    use vendetta_media::video::{Linked, Refusal};
    if kind == Linked::File {
        return vendetta_media::file::read(path, MAX_REPLY_FILE_BYTES);
    }
    let (mut file, metadata) =
        vendetta_media::video::open_within(path, MAX_REPLY_FILE_BYTES, Refusal::TooLargeHere)?;
    if metadata.len() == 0 {
        return Err(Refusal::Unsupported);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(MAX_REPLY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Refusal::Unreadable)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(Refusal::Unreadable);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let mime = match ext.as_deref() {
        Some("mov") => "video/quicktime",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "opus") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("flac") => "audio/flac",
        Some("aac") => "audio/aac",
        Some("srt" | "vtt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    Ok((bytes, mime))
}

#[cfg(test)]
pub(super) fn drain_outbound_queue(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    queue: &mut VecDeque<PendingSend>,
    heartbeat: &Heartbeat,
) {
    drain_outbound_queue_at(bot, tracker, queue, heartbeat, Instant::now());
}

/// Sends what is due. The chats a message to which was given up on, as sending it again could
/// post it twice.
pub(super) fn drain_outbound_queue_with_retry_bounds(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    queue: &mut VecDeque<PendingSend>,
    heartbeat: &Heartbeat,
    retry_min: Duration,
    retry_max: Duration,
) -> BTreeSet<i64> {
    drain_outbound_queue_with_retry_bounds_at(
        bot,
        tracker,
        queue,
        heartbeat,
        retry_min,
        retry_max,
        Instant::now(),
    )
}

pub(super) fn send_outbound_payload(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    chat_id: i64,
    thread_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    payload: &OutboundPayload,
) -> Result<()> {
    match payload {
        OutboundPayload::Chunk(chunk) => {
            send_chunk(bot, tracker, chat_id, thread_id, reply_to_message_id, chunk).map(|_| ())
        }
        OutboundPayload::Photo(image) => {
            send_photo(bot, tracker, chat_id, thread_id, reply_to_message_id, image).map(|_| ())
        }
        OutboundPayload::MediaGroup(images) => send_media_group(
            bot,
            tracker,
            chat_id,
            thread_id,
            reply_to_message_id,
            images,
        )
        .map(|_| ()),
        OutboundPayload::Video {
            bytes,
            name,
            mime,
            caption,
        } => send_video(
            bot,
            tracker,
            ReplyTarget {
                chat_id,
                thread_id,
                reply_to_message_id,
            },
            OutboundFile {
                caption: caption.as_deref(),
                filename: name,
                mime,
                bytes,
            },
        )
        .map(|_| ()),
        OutboundPayload::Audio {
            bytes,
            name,
            mime,
            caption,
        } => send_audio(
            bot,
            tracker,
            ReplyTarget {
                chat_id,
                thread_id,
                reply_to_message_id,
            },
            OutboundFile {
                caption: caption.as_deref(),
                filename: name,
                mime,
                bytes,
            },
        )
        .map(|_| ()),
        OutboundPayload::Document {
            bytes,
            name,
            mime,
            caption,
            disable_content_type_detection,
        } => send_document(
            bot,
            tracker,
            ReplyTarget {
                chat_id,
                thread_id,
                reply_to_message_id,
            },
            *disable_content_type_detection,
            OutboundFile {
                caption: caption.as_deref(),
                filename: name,
                mime,
                bytes,
            },
        )
        .map(|_| ()),
    }
}

#[cfg(test)]
pub(super) fn drain_outbound_queue_at(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    queue: &mut VecDeque<PendingSend>,
    heartbeat: &Heartbeat,
    now: Instant,
) {
    drain_outbound_queue_with_retry_bounds_at(
        bot,
        tracker,
        queue,
        heartbeat,
        Duration::from_secs(1),
        Duration::from_secs(60),
        now,
    );
}

fn drain_outbound_queue_with_retry_bounds_at(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    queue: &mut VecDeque<PendingSend>,
    heartbeat: &Heartbeat,
    retry_min: Duration,
    retry_max: Duration,
    now: Instant,
) -> BTreeSet<i64> {
    let mut dropped = BTreeSet::new();
    while let Some(front) = queue.front_mut() {
        heartbeat.beat();
        if front.next_attempt_at > now {
            break;
        }
        let send_result = send_outbound_payload(
            bot,
            tracker,
            front.chat_id,
            front.thread_id,
            front.reply_to_message_id,
            &front.payload,
        );
        match send_result {
            Ok(()) => {
                queue.pop_front();
            }
            Err(err) => {
                if let Some(refused) = err.downcast_ref::<api::Refused>()
                    && let Some(delay) = refused.retry_after
                {
                    if delay.is_zero() {
                        // The plugin stops: what is still queued is told as not posted.
                        break;
                    }
                    let min = retry_min.min(retry_max);
                    let clamped = delay.clamp(min, retry_max);
                    front.next_attempt_at = now + clamped;
                    eprintln!(
                        "vendetta-telegram-group: Telegram rate limited chat {}; retrying chunk in {}s",
                        front.chat_id,
                        clamped.as_secs()
                    );
                    break;
                }
                eprintln!(
                    "vendetta-telegram-group: dropping outbound chunk for chat {}: {err:#}",
                    front.chat_id
                );
                dropped.insert(front.chat_id);
                queue.pop_front();
            }
        }
    }
    dropped
}
