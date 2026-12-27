//! The owner's attachments on their way, as the web client sends them
//! (docs/app-protocol.md, Attachments and Uploads): photos and small files
//! inline in the `send`, videos and large files uploaded first in pieces,
//! each piece from what the server says it holds, the `send` once all are
//! complete. And blobs fetched to open in the system viewer or to preview.
use super::{Attempt, Changed, Model, Unanswered};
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
    /// The server knew it for the one it may have as its uploads began.
    known: bool,
    /// A restart lost it, though the chat may show it taken.
    pub(super) lost: bool,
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

/// Why a send whose chat the server just started without did not go.
const CHAT_AWAY: &str = "Its chat was away. Not sent.";

/// How many recent sends keep their files and mentions, for Send again.
pub(super) const SENDS_KEPT: usize = 64;

/// What a send went with, to send it again as it was.
#[derive(Clone, Default)]
pub(crate) struct Resend {
    attachments: Vec<Attachment>,
    mentions: Vec<(String, String)>,
}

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

    /// Whether Send again can send `message` as it was: text, or files
    /// this run still holds.
    pub(crate) fn can_send_again(&self, message: &models::Message) -> bool {
        if !message.offers_send_again() {
            return false;
        }
        let shown = shown_text(message);
        if message.blobs.is_empty() {
            return !shown.is_empty();
        }
        self.kept(message)
            .is_some_and(|kept| kept.attachments.len() == message.blobs.len())
    }

    fn kept(&self, message: &models::Message) -> Option<&Resend> {
        let client = message.client_id.as_ref()?;
        self.resendable
            .iter()
            .find(|(id, _)| id == client)
            .map(|(_, kept)| kept)
    }

    /// Send again on the owner's failed or refused message, as the apps' menu
    /// offers it: its words, reply, files, and what it named. A failed one
    /// goes under its own client ID, so a copy Vendetta got before the link
    /// dropped runs once; a refused one goes anew. Files are kept while the
    /// chooser runs; what it named comes from this run, else from the
    /// references block Vendetta kept with it.
    pub(crate) fn send_again(&mut self, message: &models::Message) {
        let Some(topic) = message.topic.clone() else {
            return;
        };
        if !self.can_send_again(message) {
            self.toast = Some((
                if message.blobs.is_empty() {
                    "Nothing to send."
                } else {
                    "Its files are no longer here: attach them again."
                }
                .into(),
                true,
            ));
            return;
        }
        let text = shown_text(message);
        // As it was sent: drawn from the message log, it names what is on screen.
        let sent = self.chat.find(Some(&topic), &message.id);
        let reply = sent.unwrap_or(message).reply_to.clone();
        let kept = self.kept(message).cloned();
        let attachments = kept
            .as_ref()
            .map(|kept| kept.attachments.clone())
            .unwrap_or_default();
        let named: Vec<(String, String)> = match &kept {
            Some(kept) => kept.mentions.clone(),
            None => self.named_in(message, !attachments.is_empty()),
        };
        let mentions: Vec<(&str, String)> = named
            .iter()
            .filter_map(|(kind, id)| {
                Some((crate::chat::composer::Mention::kind_of(kind)?, id.clone()))
            })
            .collect();
        match (message.delivery, &message.client_id) {
            (Some(models::Delivery::Failed), Some(id)) => {
                let id = id.clone();
                self.chat.discard(&id);
                self.settled(&id);
                self.send_as(
                    Some(id),
                    &topic,
                    &text,
                    reply.as_deref(),
                    &attachments,
                    &mentions,
                );
            }
            _ => {
                self.send(&topic, &text, reply.as_deref(), &attachments, &mentions);
            }
        }
    }

    /// A send Vendetta lost in a restart, again under its client ID, as the
    /// apps send it: its words and reply, and the files and mentions it went
    /// with while this run holds them, else what its references block named.
    /// False, sending nothing, when it had files this run no longer holds.
    pub(super) fn send_lost_again(&mut self, client_id: &str, copy: &models::Message) -> bool {
        let kept = self
            .resendable
            .iter()
            .find(|(id, _)| id == client_id)
            .map(|(_, kept)| kept.clone());
        let attachments = kept
            .as_ref()
            .map(|kept| kept.attachments.clone())
            .unwrap_or_default();
        if attachments.len() != copy.blobs.len() {
            return false;
        }
        let Some(topic) = copy.topic.clone() else {
            return true;
        };
        let named = match &kept {
            Some(kept) => kept.mentions.clone(),
            None => self.named_in(copy, false),
        };
        let mentions: Vec<(&str, String)> = named
            .iter()
            .filter_map(|(kind, id)| {
                Some((crate::chat::composer::Mention::kind_of(kind)?, id.clone()))
            })
            .collect();
        // The stale copy goes; the send shows as going again, as a new one.
        self.chat
            .remove(Some(&topic), std::slice::from_ref(&copy.id));
        self.send_as(
            Some(client_id.to_owned()),
            &topic,
            &shown_text(copy),
            copy.reply_to.as_deref(),
            &attachments,
            &mentions,
        );
        if let Some(sending) = self.sending.get_mut(client_id) {
            sending.lost = true;
        }
        true
    }

    /// What a message's references block named, as a send names it: an
    /// agent by its chat here, a task by its ID, a photo only `with_files`.
    fn named_in(&self, message: &models::Message, with_files: bool) -> Vec<(String, String)> {
        message
            .mentions
            .clone()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|link| match link.kind {
                vendetta_kit::mentions::LinkKind::Agent => {
                    let names = crate::chat::KeyNames::of(&link.id, self.own_worker.as_deref());
                    Some(("agent".to_owned(), self.topic_of(&names)?))
                }
                vendetta_kit::mentions::LinkKind::Task => Some(("task".to_owned(), link.id)),
                vendetta_kit::mentions::LinkKind::Photo => {
                    with_files.then(|| ("photo".to_owned(), link.id))
                }
            })
            .collect()
    }

    /// Discard on the owner's failed message: it goes from the chat, with
    /// the files kept to send it again.
    pub(crate) fn discard_failed(&mut self, message: &models::Message) {
        if message.delivery == Some(models::Delivery::Failed)
            && let Some(id) = &message.client_id
        {
            let id = id.clone();
            self.chat.discard(&id);
            self.settled(&id);
            self.forget_resend(&id);
            self.attempts.remove(&id);
        }
    }

    /// Lets go of what a send kept to go again: its clipboard images too,
    /// unless the send still needs them.
    fn forget_resend(&mut self, client_id: &str) {
        let Some(at) = self.resendable.iter().position(|(id, _)| id == client_id) else {
            return;
        };
        let (_, kept) = self.resendable.remove(at).expect("a kept send");
        if !self.leftover.contains_key(client_id) {
            for file in kept.attachments {
                file.discard();
            }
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
        self.resendable.retain(|(id, _)| *id != client_id);
        self.resendable.push_back((
            client_id.clone(),
            Resend {
                attachments: attachments.to_vec(),
                mentions: mentions
                    .iter()
                    .map(|(kind, id)| ((*kind).to_owned(), id.clone()))
                    .collect(),
            },
        ));
        if self.resendable.len() > SENDS_KEPT
            && let Some((oldest, _)) = self.resendable.front().cloned()
        {
            self.forget_resend(&oldest);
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
            self.fail_unsent(&client_id, "Offline. Not sent.");
            return Some(client_id);
        }
        if uploads.is_empty() {
            self.write_send(client_id.clone(), frame);
        } else {
            for upload in &uploads {
                self.outbox.push(upload.start());
            }
            let known = self.known_here(&client_id);
            let sending = Sending {
                frame,
                uploads,
                known,
                lost: false,
            };
            self.sending.insert(client_id.clone(), sending);
        }
        Some(client_id)
    }

    /// Writes a send to the server now, the one that knows its ID.
    fn write_send(&mut self, client_id: String, mut frame: Value) {
        let server = self.server();
        if let Some(reply) = frame["reply_to"].as_str()
            && let Some(entry) = self.chat.reply_entry(frame["topic"].as_str(), reply)
        {
            frame["reply_entry"] = json!(entry);
        }
        // Kept as it first was, whatever comes after.
        self.attempts
            .entry(client_id.clone())
            .or_insert_with(|| Attempt {
                device: self.device.clone(),
                at_ms: super::now_ms(),
            });
        self.outbox.push(frame.clone());
        self.chat.went_to(&client_id, server.as_deref());
        self.unanswered.insert(
            client_id,
            Unanswered {
                frame,
                again: false,
                server,
            },
        );
    }

    /// Fails a send that did not leave this device, saying why.
    fn fail_unsent(&mut self, client_id: &str, why: &str) {
        self.chat.fail_local(client_id, why);
        self.toast = Some((why.to_owned(), true));
    }

    /// [`Self::known_again`], by the server that serves now: the message went to no other.
    fn known_here(&self, client_id: &str) -> bool {
        let server = self.server();
        let server = server.as_deref().unwrap_or(vendetta_kit::chat::PAIRED);
        let message = self.chat.find_send(client_id);
        let elsewhere = message.is_some_and(|m| m.went_to.iter().any(|to| to != server));
        self.known_again(client_id) && !elsewhere
    }

    /// Whether Send again may run `message` twice: it was never confirmed, and
    /// another server serves than the one it went to, or none would know it
    /// for the same one ([`Self::known_again`]).
    pub(crate) fn may_run_twice(&self, message: &models::Message) -> bool {
        let id = message.client_id.as_deref();
        id.is_some_and(|id| !self.known_again(id))
            || message.may_run_twice(self.server().as_deref())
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
        // One found nowhere wasn't taken: it still goes.
        let going = self
            .chat
            .find_send(&client_id)
            .is_none_or(|m| m.delivery == Some(models::Delivery::Sending));
        let sending = self.sending.get_mut(&client_id).expect("found");
        if !going && !sending.lost {
            // Taken meanwhile, by its first attempt: it neither goes nor fails.
            self.sending.remove(&client_id);
            self.attempts.remove(&client_id);
            self.settled(&client_id);
            return Changed::default();
        }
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
                if sending.known && !self.known_here(&client_id) {
                    // It may have run before: the owner's to send again.
                    return self.fail_sending(&client_id, vendetta_kit::chat::UNCONFIRMED);
                }
                let mut frame = sending.frame;
                // Its chat may have another ID by now, or none while it is set aside.
                if let Some(shown) = self.chat.find_local(&client_id) {
                    frame["topic"] = json!(shown.topic);
                } else if self.chat.find_aside(&client_id).is_some() {
                    return self.fail_sending(&client_id, CHAT_AWAY);
                }
                self.write_send(client_id, frame);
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
        self.fail_unsent(client_id, why);
        self.settled(client_id);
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
            // A clipboard image stays while Send again may want it.
            let kept = self.resendable.iter().any(|(id, _)| id == client_id);
            for file in leftover.files {
                if !kept {
                    file.discard();
                }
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
        let name = blob.file_name.clone().unwrap_or_else(|| {
            let extension = blob.mime.split('/').nth(1).unwrap_or("bin");
            format!("attachment.{extension}")
        });
        if self.read_logged(&blob.id, Some(name.clone())) {
            return;
        }
        if models::is_video(blob) {
            self.media(&blob.id);
            return;
        }
        let request = self.next_id("open");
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
        if self.fetch_logged(blob) {
            return;
        }
        let request = self.next_id("preview");
        self.outbox
            .push(json!({"type": "fetch", "blob": blob, "request": request}));
        self.fetching
            .insert(blob.to_owned(), Fetching::Preview { request });
    }

    /// A fetched blob's bytes, in base64, opened or previewed.
    pub(super) fn fetched(&mut self, blob: &str, data: &str) {
        let Some(fetching) = self.fetching.remove(blob) else {
            return;
        };
        let Ok(bytes) = STANDARD.decode(data) else {
            return;
        };
        match fetching {
            Fetching::Preview { .. } => self.arrived.push(Arrived::Preview {
                blob: blob.to_owned(),
                bytes,
            }),
            Fetching::Open { name, .. } => self.open_bytes(blob, &name, &bytes),
        }
    }

    /// Opens a file's `bytes` from a private copy, told from others of its `name` by its `id`.
    pub(super) fn open_bytes(&mut self, id: &str, name: &str, bytes: &[u8]) {
        let name: String = name
            .chars()
            .map(|c| if c == '/' || c.is_control() { '_' } else { c })
            .collect();
        let folder = self.open_folder.clone();
        let short: String = id.chars().rev().take(8).collect();
        let path = folder.join(format!("{short}-{name}"));
        let written = path.exists()
            || attach::private_dir(&folder)
                .and_then(|()| Ok(vendetta_safe_fs::write_private_new(&path, bytes)?))
                .is_ok();
        if written {
            self.arrived.push(Arrived::Open(path));
        } else {
            self.toast = Some((format!("Could not keep {name} to open it"), true));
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

    /// A `media` request's answer: its whole `media_result` with a URL to
    /// open, or why there is none.
    pub(super) fn media_result(&mut self, outcome: Result<Value, String>) {
        let why = match outcome {
            Ok(frame) => match frame["url"].as_str() {
                Some(url) if frame["ok"] == true => {
                    self.arrived.push(Arrived::Media(url.to_owned()));
                    return;
                }
                _ => frame["message"]
                    .as_str()
                    .unwrap_or("It can no longer be opened")
                    .to_owned(),
            },
            Err(message) => message,
        };
        self.toast = Some((why, true));
    }
}

/// A message's words as the owner wrote them (the kit keeps Vendetta's
/// references block apart, as `mentions`), or a voice note's transcript.
fn shown_text(message: &models::Message) -> String {
    message.resend_text().unwrap_or_default()
}
