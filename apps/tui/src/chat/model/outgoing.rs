//! The owner's attachments on their way, as the web client sends them
//! (docs/app-protocol.md, Attachments and Uploads): photos and small files
//! inline in the `send`, videos and large files uploaded first in pieces,
//! each piece from what the server says it holds, the `send` once all are
//! complete. And blobs fetched to open in the system viewer or to preview.
use super::{Changed, Model, Unanswered};
use crate::chat::attach::{self, Attachment, Kind};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use vendetta_kit::models::{self, Blob};

/// A send waiting on its uploads.
pub(super) struct Sending {
    frame: Value,
    uploads: Vec<Upload>,
}

struct Upload {
    id: String,
    path: PathBuf,
    name: String,
    kind: Kind,
    mime: String,
    size: u64,
    complete: bool,
    /// The server lost it once and it started over.
    restarted: bool,
}

impl Upload {
    fn start(&self) -> Value {
        json!({"type": "upload_start", "upload": self.id, "kind": self.kind.wire(),
               "mime": self.mime, "size": self.size, "file_name": self.name})
    }
}

/// What a send leaves to do once Vendetta took it or refused it.
#[derive(Default)]
pub(super) struct Leftover {
    uploads: Vec<String>,
    files: Vec<Attachment>,
}

/// A blob being fetched, by its ID.
pub(super) enum Fetching {
    /// To open: written to a private file first.
    Open { request: String, name: String },
    /// An image for its inline preview.
    Preview { request: String },
}

/// What arrived for the view to act on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Arrived {
    /// A file to open in the system viewer.
    Open(PathBuf),
    /// A `/media/` path on the app's server, to open in the browser.
    Media(String),
    /// An image's bytes for its inline preview.
    Preview { blob: String, bytes: Vec<u8> },
}

/// How many recent sends keep what they named, for Send again.
pub(super) const MENTIONS_KEPT: usize = 64;

impl Model {
    /// Sends the owner's message with its attachments; its local copy shows
    /// at once. None when there is nothing to send or it cannot go.
    pub(crate) fn send(
        &mut self,
        topic: &str,
        text: &str,
        reply_to: Option<&str>,
        attachments: &[Attachment],
        mentions: &[(&str, String)],
    ) -> Option<String> {
        self.send_as(None, topic, text, reply_to, attachments, mentions)
    }

    /// Send again on the owner's failed or refused message, as the apps' menu
    /// offers it. A failed one goes under its own client ID, so a copy
    /// Vendetta got before the link dropped runs once; a refused one goes
    /// anew. Its files are not kept to send again.
    pub(crate) fn send_again(&mut self, message: &models::Message) {
        let (Some(topic), Some(text)) = (message.topic.clone(), message.resend_text()) else {
            self.toast = Some(("Nothing to send.".into(), true));
            return;
        };
        if !message.offers_send_again() || !message.blobs.is_empty() {
            return;
        }
        let reply = message.reply_to.clone();
        // It names what it named the first time.
        let kept: Vec<(String, String)> = message
            .client_id
            .as_ref()
            .and_then(|client| self.mentioned.iter().find(|(id, _)| id == client))
            .map(|(_, kept)| kept.clone())
            .unwrap_or_default();
        let mentions: Vec<(&str, String)> = kept
            .iter()
            .map(|(kind, id)| (kind.as_str(), id.clone()))
            .collect();
        match (message.delivery, &message.client_id) {
            (Some(models::Delivery::Failed), Some(id)) => {
                let id = id.clone();
                self.chat.discard(&id);
                self.settled(&id);
                self.send_as(Some(id), &topic, &text, reply.as_deref(), &[], &mentions);
            }
            _ => {
                self.send(&topic, &text, reply.as_deref(), &[], &mentions);
            }
        }
    }

    /// Discard on the owner's failed message: it goes from the chat.
    pub(crate) fn discard_failed(&mut self, message: &models::Message) {
        if message.delivery == Some(models::Delivery::Failed)
            && let Some(id) = &message.client_id
        {
            let id = id.clone();
            self.chat.discard(&id);
            self.settled(&id);
            self.mentioned.retain(|(kept, _)| *kept != id);
        }
    }

    fn send_as(
        &mut self,
        client_id: Option<String>,
        topic: &str,
        text: &str,
        reply_to: Option<&str>,
        attachments: &[Attachment],
        mentions: &[(&str, String)],
    ) -> Option<String> {
        let text = text.trim();
        if text.is_empty() && attachments.is_empty() {
            return None;
        }
        let plan = match attach::plan(attachments) {
            Ok(plan) => plan,
            Err(error) => {
                self.toast = Some((error.to_string(), true));
                return None;
            }
        };
        let client_id = client_id.unwrap_or_else(|| self.next_id("tui"));
        self.mentioned.retain(|(id, _)| *id != client_id);
        if !mentions.is_empty() {
            let kept = mentions
                .iter()
                .map(|(kind, id)| ((*kind).to_owned(), id.clone()))
                .collect();
            self.mentioned.push_back((client_id.clone(), kept));
            if self.mentioned.len() > MENTIONS_KEPT {
                self.mentioned.pop_front();
            }
        }
        let mut wire = Vec::new();
        let mut blobs = Vec::new();
        let mut uploads = Vec::new();
        for (index, (attachment, &upload)) in attachments.iter().zip(&plan).enumerate() {
            let local = format!("local-{client_id}-{index}");
            blobs.push(
                json!({"id": local, "mime": attachment.mime, "size": attachment.size,
                              "file_name": attachment.name}),
            );
            let mut item = json!({"kind": attachment.kind.wire(), "mime": attachment.mime,
                                  "file_name": attachment.name});
            if upload {
                let id = format!("{client_id}-{index}");
                item["upload"] = json!(id);
                uploads.push(Upload {
                    id,
                    path: attachment.path.clone(),
                    name: attachment.name.clone(),
                    kind: attachment.kind,
                    mime: attachment.mime.clone(),
                    size: attachment.size,
                    complete: false,
                    restarted: false,
                });
            } else {
                match std::fs::read(&attachment.path) {
                    Ok(bytes) => item["data"] = json!(STANDARD.encode(bytes)),
                    Err(error) => {
                        self.toast =
                            Some((format!("Could not read {}: {error}", attachment.name), true));
                        return None;
                    }
                }
            }
            wire.push(item);
        }
        let kind = match attachments {
            [] => "text",
            [one] => match one.kind {
                Kind::Photo => "image",
                Kind::Video => "video",
                Kind::Document => "document",
            },
            _ => "album",
        };
        let mut local = json!({"topic": topic, "ts": super::now_ms(), "kind": kind, "text": text,
                               "blobs": blobs});
        let mut frame = json!({"type": "send", "client_id": client_id, "topic": topic});
        if !text.is_empty() {
            frame["text"] = json!(text);
        }
        if !wire.is_empty() {
            frame["attachments"] = json!(wire);
        }
        if !mentions.is_empty() {
            frame["mentions"] = super::mention_refs(mentions);
        }
        if let Some(reply) = reply_to {
            local["reply_to"] = json!(reply);
            frame["reply_to"] = json!(reply);
        }
        for (index, attachment) in attachments.iter().enumerate() {
            self.local_files.insert(
                format!("local-{client_id}-{index}"),
                attachment.path.clone(),
            );
        }
        self.chat.add_outgoing(&client_id, &local);
        self.leftover.insert(
            client_id.clone(),
            Leftover {
                uploads: uploads.iter().map(|u| u.id.clone()).collect(),
                files: attachments
                    .iter()
                    .filter(|a| a.temporary)
                    .cloned()
                    .collect(),
            },
        );
        if !self.online() {
            self.chat.fail_unconfirmed_except(&self.held());
            self.toast = Some(("Offline. Not sent.".into(), true));
            return Some(client_id);
        }
        if uploads.is_empty() {
            self.outbox.push(frame.clone());
            self.unanswered.insert(
                client_id.clone(),
                Unanswered {
                    frame,
                    again: false,
                },
            );
        } else {
            for upload in &uploads {
                self.outbox.push(upload.start());
            }
            self.sending
                .insert(client_id.clone(), Sending { frame, uploads });
        }
        Some(client_id)
    }

    /// The sends still going: those written and unanswered, and those uploading.
    pub(super) fn held(&self) -> Vec<String> {
        self.unanswered
            .keys()
            .chain(self.sending.keys())
            .cloned()
            .collect()
    }

    /// A new connection: each upload asks where the server stands.
    pub(super) fn resume_uploads(&mut self) {
        for sending in self.sending.values() {
            for upload in sending.uploads.iter().filter(|u| !u.complete) {
                self.outbox.push(upload.start());
            }
        }
    }

    /// `upload_status`: the next piece from what the server holds, the send
    /// once every upload is complete.
    pub(super) fn upload_status(&mut self, status: &Value) -> Changed {
        let Some(id) = status["upload"].as_str() else {
            return Changed::default();
        };
        let Some((client_id, at)) = self.sending.iter().find_map(|(client_id, sending)| {
            let at = sending.uploads.iter().position(|u| u.id == id)?;
            Some((client_id.clone(), at))
        }) else {
            return Changed::default();
        };
        let sending = self.sending.get_mut(&client_id).expect("found");
        let upload = &mut sending.uploads[at];
        if let Some(message) = status["message"].as_str() {
            // The server no longer holds it: once more from the start.
            if !upload.restarted {
                upload.restarted = true;
                let start = upload.start();
                self.outbox.push(start);
                return Changed::default();
            }
            let why = format!("{} did not upload: {message}", upload.name);
            return self.fail_sending(&client_id, &why);
        }
        if status["complete"] == true {
            upload.complete = true;
            if sending.uploads.iter().all(|u| u.complete) {
                let sending = self.sending.remove(&client_id).expect("found");
                self.outbox.push(sending.frame.clone());
                self.unanswered.insert(
                    client_id,
                    Unanswered {
                        frame: sending.frame,
                        again: false,
                    },
                );
            }
            return Changed::default();
        }
        let received = status["received"].as_u64().unwrap_or(0);
        if received >= upload.size {
            let why = format!("{} did not upload: Vendetta did not take it.", upload.name);
            return self.fail_sending(&client_id, &why);
        }
        let chunk = status["chunk"]
            .as_u64()
            .filter(|&chunk| chunk > 0)
            .unwrap_or(attach::MAX_CHUNK)
            .min(attach::MAX_CHUNK);
        let end = (received + chunk).min(upload.size);
        let piece = std::fs::File::open(&upload.path).and_then(|mut file| {
            file.seek(SeekFrom::Start(received))?;
            let mut piece = Vec::with_capacity((end - received) as usize);
            file.take(end - received).read_to_end(&mut piece)?;
            Ok(piece)
        });
        match piece {
            Ok(piece) if piece.len() as u64 == end - received => {
                self.outbox.push(
                    json!({"type": "upload_chunk", "upload": id, "offset": received,
                                        "data": STANDARD.encode(piece)}),
                );
                Changed::default()
            }
            _ => {
                let why = format!("Could not read {}", upload.name);
                self.fail_sending(&client_id, &why)
            }
        }
    }

    fn fail_sending(&mut self, client_id: &str, why: &str) -> Changed {
        self.sending.remove(client_id);
        let held = self.held();
        self.chat.fail_unconfirmed_except(&held);
        self.settled(client_id);
        self.toast = Some((why.to_owned(), true));
        Changed {
            open: true,
            ..Changed::default()
        }
    }

    /// Vendetta took or refused a send: it no longer needs its uploads or
    /// its clipboard images.
    pub(super) fn settled(&mut self, client_id: &str) {
        if let Some(leftover) = self.leftover.remove(client_id) {
            for upload in leftover.uploads {
                self.outbox
                    .push(json!({"type": "upload_cancel", "upload": upload}));
            }
            for file in leftover.files {
                file.discard();
            }
        }
        let prefix = format!("local-{client_id}-");
        self.local_files.retain(|id, _| !id.starts_with(&prefix));
    }

    /// Opens `blob` in the system viewer: a local copy as it is, a video in
    /// the browser through `media`, anything else fetched to a private file.
    pub(crate) fn open_blob(&mut self, blob: &Blob) {
        if let Some(path) = self.local_files.get(&blob.id) {
            self.arrived.push(Arrived::Open(path.clone()));
            return;
        }
        if blob.id.starts_with("local-") {
            self.toast = Some(("It is still sending.".into(), false));
            return;
        }
        if models::is_video(blob) {
            self.media(&blob.id);
            return;
        }
        let request = self.next_id("open");
        let name = blob.file_name.clone().unwrap_or_else(|| {
            let extension = blob.mime.split('/').nth(1).unwrap_or("bin");
            format!("attachment.{extension}")
        });
        self.outbox
            .push(json!({"type": "fetch", "blob": blob.id, "request": request}));
        self.fetching
            .insert(blob.id.clone(), Fetching::Open { request, name });
    }

    fn media(&mut self, blob: &str) {
        let request = self.next_id("media");
        self.outbox
            .push(json!({"type": "media", "request": request, "blob": blob}));
        self.opening_media.insert(request);
    }

    /// An image's bytes for its preview, asked once.
    pub(crate) fn want_preview(&mut self, blob: &str) {
        if !self.previews_asked.insert(blob.to_owned()) {
            return;
        }
        if let Some(path) = self.local_files.get(blob) {
            if let Ok(bytes) = std::fs::read(path) {
                self.arrived.push(Arrived::Preview {
                    blob: blob.to_owned(),
                    bytes,
                });
            }
            return;
        }
        if blob.starts_with("local-") || !self.online() {
            // Asked again once it has its own ID or the link is back.
            self.previews_asked.remove(blob);
            return;
        }
        let request = self.next_id("preview");
        self.outbox
            .push(json!({"type": "fetch", "blob": blob, "request": request}));
        self.fetching
            .insert(blob.to_owned(), Fetching::Preview { request });
    }

    /// `blob`: a fetched blob's bytes, opened or previewed.
    pub(super) fn fetched(&mut self, frame: &Value) {
        let Some(blob) = frame["blob"].as_str() else {
            return;
        };
        let Some(fetching) = self.fetching.remove(blob) else {
            return;
        };
        let Some(bytes) = frame["data"]
            .as_str()
            .and_then(|data| STANDARD.decode(data).ok())
        else {
            return;
        };
        match fetching {
            Fetching::Preview { .. } => self.arrived.push(Arrived::Preview {
                blob: blob.to_owned(),
                bytes,
            }),
            Fetching::Open { name, .. } => {
                let name: String = name
                    .chars()
                    .map(|c| if c == '/' || c.is_control() { '_' } else { c })
                    .collect();
                let folder = self.open_folder.clone();
                let short: String = blob.chars().rev().take(8).collect();
                let path = folder.join(format!("{short}-{name}"));
                let written = path.exists()
                    || attach::private_dir(&folder)
                        .and_then(|()| attach::write_private(&path, &bytes))
                        .is_ok();
                if written {
                    self.arrived.push(Arrived::Open(path));
                } else {
                    self.toast = Some((format!("Could not keep {name} to open it"), true));
                }
            }
        }
    }

    /// A refusal of a fetch: a kept file too large to fetch opens through
    /// `media`; a preview stays the line. True when it was one.
    pub(super) fn fetch_refused(&mut self, id: &str, message: &str) -> bool {
        let Some(blob) = self.fetching.iter().find_map(|(blob, fetching)| {
            let (Fetching::Open { request, .. } | Fetching::Preview { request }) = fetching;
            (request == id).then(|| blob.clone())
        }) else {
            return false;
        };
        match self.fetching.remove(&blob) {
            Some(Fetching::Open { .. }) if blob.starts_with("m-") => self.media(&blob),
            Some(Fetching::Open { .. }) => self.toast = Some((message.to_owned(), true)),
            _ => {}
        }
        true
    }

    /// `media_result`: a URL to open, or why there is none.
    pub(super) fn media_result(&mut self, frame: &Value) {
        let Some(request) = frame["request"].as_str() else {
            return;
        };
        if !self.opening_media.remove(request) {
            return;
        }
        match frame["url"].as_str() {
            Some(url) if frame["ok"] == true => self.arrived.push(Arrived::Media(url.to_owned())),
            _ => {
                let why = frame["message"]
                    .as_str()
                    .unwrap_or("It can no longer be opened");
                self.toast = Some((why.to_owned(), true));
            }
        }
    }
}
