//! A device's requests: each frame read and answered, and calls to the
//! worker run off the session's thread within bounds.
use super::*;

/// The most chats one `read` marks.
pub(super) const MAX_READS: usize = 2000;

/// Input for a chat another worker of the fleet runs, sent directly to this
/// one: read-only here (docs/app-protocol.md, "Workers").
pub(super) const ELSEWHERE: &str = "This chat's worker can't be reached from here.";

/// Refuses input for `topic` when it is another worker's chat on this
/// worker's own app; the coordinator's app reaches every worker.
fn refuse_elsewhere(shared: &Shared, topic: &str) -> Result<()> {
    if !super::coordinator::own_app() && shared.hub.lock().elsewhere(topic) {
        bail!("worker_unreachable: {ELSEWHERE}");
    }
    Ok(())
}

/// As [`refuse_elsewhere`], for a conversation named by its key, as a
/// history entry is: another worker's is wrapped with its id.
fn refuse_elsewhere_key(shared: &Shared, key: &str) -> Result<()> {
    if super::coordinator::own_app() {
        return Ok(());
    }
    let own = shared.hub.lock().worker_id.clone();
    if let (Some(own), Some((worker, _))) = (own, vendetta_protocol::worker_identity(key))
        && worker != own
    {
        bail!("worker_unreachable: {ELSEWHERE}");
    }
    Ok(())
}

/// The chats an `agents` request that changes something names: `topic`,
/// `topics`, `manager`, `members`, and `managers`.
fn named_chats(args: &Value) -> Vec<&str> {
    let mut chats: Vec<&str> = ["topic", "manager"]
        .into_iter()
        .filter_map(|field| args[field].as_str())
        .collect();
    for field in ["topics", "members", "managers"] {
        if let Some(list) = args[field].as_array() {
            chats.extend(list.iter().filter_map(Value::as_str));
        }
    }
    chats
}

/// A request's short ID: a string of 1 to 64 bytes.
fn short_field<'a>(value: Option<&'a str>, missing: &'static str) -> Result<&'a str> {
    value
        .filter(|id| !id.is_empty() && id.len() <= 64)
        .context(missing)
}

/// A request frame read as its wire type, refused as `what`.
pub(super) fn read_frame<T: serde::de::DeserializeOwned>(
    value: &Value,
    what: &'static str,
) -> Result<T> {
    serde_json::from_value(value.clone()).context(what)
}

/// The most a `transcribe` recording holds, and how much of it is heard.
const TRANSCRIBE_BYTES: usize = 1024 * 1024;
const TRANSCRIBE_SECONDS: u32 = 30;

pub(super) fn handle(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    value: &Value,
) -> Option<Value> {
    let kind = value["type"].as_str().unwrap_or_default();
    let result = (|| -> Result<Option<Value>> {
        match kind {
            "ping" => Ok(Some(wire::tagged("pong", &wire::Bare {}))),
            // A client's copy a `progress` event did not apply to.
            "get_message" => {
                let request: wire::GetMessage = read_frame(value, "Invalid message request")?;
                ensure!(
                    !request.id.is_empty() && request.id.len() <= 64,
                    "Missing message ID"
                );
                Ok(Some(
                    shared.hub.lock().message_copy(request.topic, &request.id),
                ))
            }
            "older" => {
                let request: wire::Older = read_frame(value, "Invalid older request")?;
                ensure!(
                    !request.request.is_empty()
                        && request.request.len() <= 64
                        && !request.before.is_empty()
                        && request.before.len() <= 64,
                    "Missing request or message ID"
                );
                Ok(Some(shared.hub.lock().older(request)))
            }
            "retry_history" => {
                let request: wire::RetryHistory = read_frame(value, "Invalid history retry")?;
                ensure!(
                    !request.topic.is_empty() && request.topic.len() <= 64,
                    "Missing topic"
                );
                let mut hub = shared.hub.lock();
                if hub.retry_history(&request.topic) {
                    drop(hub);
                    shared.hub.changed.notify_all();
                }
                Ok(None)
            }
            "send" => {
                let send: wire::SendRequest = read_frame(value, "Invalid send")?;
                let client_id =
                    short_field(send.client_id.as_deref(), "Missing client message ID")?.to_owned();
                // The same send again, after a dropped link: its first result, run once.
                if let Some(
                    crate::app::ledger::Outcome::Sent { message }
                    | crate::app::ledger::Outcome::Queued { message, .. },
                ) = shared.hub.lock().command(device, &client_id)
                {
                    return Ok(Some(wire::tagged(
                        "sent",
                        &wire::Sent {
                            client_id,
                            id: message,
                        },
                    )));
                }
                let outcome = (|| -> Result<String> {
                    let topic = send.topic.clone();
                    // Another worker's chat, direct to this one: it would never arrive.
                    if let Some(topic) = &topic {
                        refuse_elsewhere(shared, topic)?;
                    }
                    if let Some(topic) = &topic
                        && starting::starting_chat(shared, topic)
                    {
                        // A starting chat reads its agent's terminal; nothing
                        // reaches the agent's input until it is bound.
                        let text = send.text.as_deref().unwrap_or_default().trim();
                        let bare = send.attachments.as_ref().is_none_or(Vec::is_empty)
                            && send.reply_to.is_none()
                            && send.marks.is_none();
                        if bare && starting::READ_ONLY.contains(&text) {
                            return starting::read_starting(shared, topic, &client_id, text);
                        }
                        if shared.hub.lock().start_of(topic).is_some() {
                            bail!("starting: {}", wire::Refusal::Starting.sentence());
                        }
                    }
                    let attachments = attachments(
                        shared,
                        device,
                        send.attachments.as_deref().unwrap_or_default(),
                    )?;
                    // Taken before `submit`, which locks the hub itself.
                    let preamble = shared
                        .hub
                        .lock()
                        .command_marker(connection, topic.as_deref());
                    // The owner speaks to the Master: what the feed holds goes with it.
                    let postscript = preamble
                        .as_ref()
                        .and_then(|_| super::watchers::feed_notice(shared));
                    let kinds: Vec<AttachmentKind> = attachments
                        .iter()
                        .map(|attachment| attachment.kind)
                        .collect();
                    let mentions = send.mentions.as_deref().unwrap_or_default();
                    let marks = send.marks.unwrap_or_default();
                    ensure!(
                        marks.len() <= crate::marks::MAX_MARKS,
                        "Send 1 to {} marks",
                        crate::marks::MAX_MARKS
                    );
                    shared.hub.submit(OwnerInput {
                        client_id: client_id.clone(),
                        device: Some(device.to_owned()),
                        topic,
                        text: send
                            .text
                            .as_deref()
                            .filter(|text| !text.trim().is_empty())
                            .map(|text| with_references(shared, text, mentions, &kinds))
                            .transpose()?,
                        reply_to: send.reply_to,
                        progress_item: send.progress_item,
                        attachments,
                        page: send.page,
                        marks,
                        page_marks: page_marks(shared, send.page_marks)?,
                        preamble,
                        postscript,
                    })
                })();
                Ok(Some(match outcome {
                    Ok(id) => wire::tagged("sent", &wire::Sent { client_id, id }),
                    Err(error) => {
                        let (reason, message) = explain(&error);
                        wire::tagged(
                            "send_failed",
                            &wire::SendFailed {
                                client_id,
                                reason,
                                message,
                            },
                        )
                    }
                }))
            }
            "upload_start" | "upload_chunk" => {
                // Named in the refusal, though the frame may not read as its type.
                let upload = value["upload"].as_str().unwrap_or_default().to_owned();
                let status = (|| -> Result<wire::UploadStatus> {
                    if kind == "upload_start" {
                        let start: wire::UploadStart = read_frame(value, "Invalid upload")?;
                        return shared.uploads().start(device, start);
                    }
                    let chunk: wire::UploadChunk = read_frame(value, "Invalid upload piece")?;
                    ensure!(
                        chunk.data.len() <= crate::app_upload::MAX_CHUNK / 3 * 4 + 4,
                        "Upload pieces are at most 4 MiB"
                    );
                    let bytes = STANDARD
                        .decode(&chunk.data)
                        .context("Invalid upload encoding")?;
                    shared
                        .uploads()
                        .chunk(device, chunk.offset, &chunk.upload, &bytes)
                })();
                let status = status.unwrap_or_else(|error| wire::UploadStatus {
                    upload,
                    received: 0,
                    size: 0,
                    chunk: crate::app_upload::CHUNK,
                    complete: false,
                    message: Some(format!("{error:#}")),
                });
                Ok(Some(wire::tagged("upload_status", &status)))
            }
            "upload_cancel" => {
                let cancel: wire::UploadCancel = read_frame(value, "Invalid upload")?;
                shared.uploads().cancel(device, &cancel.upload);
                Ok(None)
            }
            "press" => {
                let press: wire::Press = read_frame(value, "Invalid press")?;
                let message = press.message.as_deref().context("Missing message")?;
                let data = press.data.as_deref().context("Missing choice")?;
                // The same press again, after a dropped link: taken once already.
                let request = press
                    .request
                    .as_deref()
                    .map(|id| short_field(Some(id), "Invalid request ID").map(str::to_owned))
                    .transpose()?;
                if let Some(request) = &request
                    && shared.hub.lock().command(device, request).is_some()
                {
                    return Ok(None);
                }
                if let Some(topic) = &press.topic {
                    refuse_elsewhere(shared, topic)?;
                }
                shared.hub.press(
                    connection,
                    press.topic.clone(),
                    message,
                    data,
                    press.vault.as_deref(),
                    press.value,
                )?;
                if let Some(request) = &request {
                    shared
                        .hub
                        .lock()
                        .finish_command(device, request, &Value::Null);
                }
                Ok(None)
            }
            "read" => {
                let read: wire::ReadRequest = read_frame(value, "Invalid read marker")?;
                let marker = |topic: &Option<String>, upto: &Option<String>| {
                    let upto = upto
                        .as_deref()
                        .and_then(|id| id.parse().ok())
                        .context("Invalid read marker")?;
                    anyhow::Ok((topic.clone(), upto))
                };
                // One chat, or `reads`: many at once, as a project's Mark as Read.
                let reads = match &read.reads {
                    Some(list) => {
                        ensure!(
                            list.len() <= MAX_READS,
                            "Too many chats to mark read at once"
                        );
                        list.iter()
                            .map(|mark| marker(&mark.topic, &mark.upto))
                            .collect::<Result<Vec<_>>>()?
                    }
                    None => vec![marker(&read.topic, &read.upto)?],
                };
                shared.hub.lock().mark_reads(&reads)?;
                shared.hub.changed.notify_all();
                Ok(None)
            }
            "fetch" => {
                let fetch: wire::Fetch = read_frame(value, "Invalid fetch")?;
                let id = fetch.blob.as_deref().context("Missing attachment")?;
                let blob = |mime: String, data: &[u8]| wire::Blob {
                    blob: id.to_owned(),
                    mime,
                    file_name: None,
                    duration: None,
                    owner: None,
                    topic: None,
                    data: STANDARD.encode(data),
                };
                if crate::media_store::is_clip(id) {
                    // The owner's voice recordings come whole, as sent.
                    let (bytes, meta) = shared
                        .hub
                        .media()
                        .read_clip(id)
                        .context("The attachment is no longer available")?;
                    let topic = meta.topics.first().filter(|topic| !topic.is_empty());
                    return Ok(Some(wire::tagged(
                        "blob",
                        &wire::Blob {
                            file_name: meta.name.clone(),
                            duration: meta.duration_ms.map(|ms| ms / 1000),
                            owner: Some(true),
                            topic: topic.cloned(),
                            ..blob(meta.mime.clone(), &bytes)
                        },
                    )));
                }
                if crate::media_store::is_pinned(id) {
                    let media = shared.hub.media();
                    let meta = media
                        .meta(id)
                        .context("The attachment is no longer available")?;
                    ensure!(
                        meta.mime.starts_with("image/"),
                        "Use media for videos, audio, and uploaded files"
                    );
                    let (bytes, meta) = media
                        .read_image(id)
                        .context("The attachment is no longer available")?;
                    return Ok(Some(wire::tagged(
                        "blob",
                        &wire::Blob {
                            file_name: meta.name.clone(),
                            ..blob(meta.mime.clone(), &bytes)
                        },
                    )));
                }
                if is_logo_blob(id) {
                    let (bytes, mime) = logo(shared, id)?;
                    return Ok(Some(wire::tagged(
                        "blob",
                        &blob(mime.to_string(), bytes.as_slice()),
                    )));
                }
                // A picture the worker drew for a chat it shows: its bytes never change.
                if crate::app::is_picture(id) {
                    ensure!(
                        shared.hub.lock().picture_shown(id),
                        "The attachment is no longer available"
                    );
                    let png = agents::client(shared)?
                        .request_timeout(
                            &vendetta_protocol::rpc::ui::PictureRead { id: id.to_owned() },
                            std::time::Duration::from_secs(10),
                        )
                        .context("The attachment is no longer available")?
                        .png;
                    let bytes = STANDARD
                        .decode(png)
                        .context("The attachment is no longer available")?;
                    return Ok(Some(wire::tagged(
                        "blob",
                        &blob("image/png".to_owned(), &bytes),
                    )));
                }
                let held = if id.starts_with("avatar-") {
                    shared.hub.lock().avatar(id)
                } else {
                    let (held, pages) = {
                        let mut state = shared.hub.lock();
                        (state.touch_blob(id), state.pages.clone())
                    };
                    held.or_else(|| crate::app::stored_page(id, &pages))
                }
                .context("The attachment is no longer available")?;
                Ok(Some(wire::tagged(
                    "blob",
                    &wire::Blob {
                        file_name: held.file_name.clone(),
                        duration: held.duration,
                        owner: Some(held.owner),
                        topic: held.topic.clone(),
                        ..blob(held.mime.clone(), held.bytes.as_slice())
                    },
                )))
            }
            "media" => {
                let media: wire::MediaRequest = read_frame(value, "Invalid media request")?;
                let request = short_field(media.request.as_deref(), "Missing request")?;
                let blob = media.blob.as_deref().unwrap_or_default();
                let found = crate::media_store::is_pinned(blob)
                    .then(|| shared.hub.media().meta(blob).cloned())
                    .flatten();
                let Some(meta) = found else {
                    // Gone only for a copy kept once and removed since.
                    let gone = shared.hub.media().was_removed(blob);
                    return Ok(Some(wire::tagged(
                        "media_result",
                        &wire::MediaResult {
                            request: request.to_owned(),
                            ok: false,
                            gone: gone.then_some(true),
                            message: Some(
                                if gone {
                                    "This media is no longer kept"
                                } else {
                                    "Unknown media"
                                }
                                .to_owned(),
                            ),
                            ..Default::default()
                        },
                    )));
                };
                let (token, expires_ms) = shared
                    .media_urls
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .issue(device, blob, crate::app_devices::now_ms())?;
                let name = crate::app_media::url_name(&meta);
                Ok(Some(wire::tagged(
                    "media_result",
                    &wire::MediaResult {
                        request: request.to_owned(),
                        ok: true,
                        url: Some(crate::app_media::url(&token, &name)),
                        expires_ms: Some(expires_ms),
                        ..Default::default()
                    },
                )))
            }
            // The worker hears of it from the command mode thread.
            "command" => {
                let command: wire::CommandMode = read_frame(value, "Invalid command mode")?;
                let on = command.on.context("Say whether command mode is on")?;
                let looking_at = match command.looking_at {
                    None => None,
                    Some(hash) if crate::app::is_hash(&hash) => Some(hash.to_ascii_lowercase()),
                    Some(_) => bail!("looking_at is a conversation hash"),
                };
                shared.hub.lock().set_command(connection, on, looking_at);
                Ok(None)
            }
            "presence" => {
                let presence: wire::Presence = read_frame(value, "Invalid presence")?;
                let mut state = shared.hub.lock();
                if presence.foreground == Some(true) {
                    state.foreground.insert(connection, presence.topic);
                } else {
                    state.foreground.remove(&connection);
                }
                Ok(None)
            }
            "push_token" => {
                let push: wire::PushToken = read_frame(value, "Invalid push token")?;
                let token = push.token.unwrap_or_default().to_ascii_lowercase();
                ensure!(
                    crate::app_devices::valid_push_token(&token),
                    "Invalid push token"
                );
                let sandbox = push.sandbox.unwrap_or(false);
                let bundle = push.bundle.filter(|bundle| !bundle.is_empty());
                ensure!(
                    bundle.as_deref().is_none_or(crate::apns::valid_bundle),
                    "Invalid bundle identifier"
                );
                shared.store.update(|devices| {
                    // A token belongs to exactly one paired device.
                    for record in devices.devices.iter_mut() {
                        if record.push.as_ref().is_some_and(|push| push.token == token) {
                            record.push = None;
                        }
                    }
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    // Heard from it now: the newer copy across the fleet.
                    record.last_seen_ms = crate::app_devices::now_ms();
                    record.push = Some(crate::app_devices::PushToken {
                        token: token.clone(),
                        sandbox,
                        bundle: bundle.clone(),
                    });
                    Ok(())
                })?;
                Ok(Some(wire::tagged("push_registered", &wire::Bare {})))
            }
            "live" => {
                ensure!(
                    shared.live_activities,
                    "Live Activities need APNs on this server"
                );
                let live: wire::Live = read_frame(value, "Invalid Live Activities")?;
                let report = crate::live_activity::Report::read(&live)?;
                let described = report.describe();
                let mut said = shared
                    .live_said
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if said.get(device) != Some(&described) {
                    eprintln!("Live Activities: device {device} reports {described}");
                    said.insert(device.to_owned(), described);
                }
                drop(said);
                let reply = wire::tagged("live_registered", &report.registered());
                shared.store.update(|devices| {
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    record.last_seen_ms = crate::app_devices::now_ms();
                    record.live = Some(report.merge(
                        record.live.take().unwrap_or_default(),
                        crate::app_devices::now_ms(),
                    ));
                    Ok(())
                })?;
                Ok(Some(reply))
            }
            "web_push_subscribe" => {
                let key = shared
                    .web_push_key
                    .as_deref()
                    .context("Web push is off on this server")?;
                let subscribe: wire::WebPushSubscribe =
                    read_frame(value, "Invalid push subscription")?;
                // A subscription made with an older key would only be refused.
                ensure!(
                    subscribe.key.as_deref() == Some(key),
                    "The subscription is for another server key"
                );
                let mut subscription =
                    crate::web_push::Subscription::parse(&subscribe.subscription)?;
                subscription.key = Some(key.to_owned());
                shared.store.update(|devices| {
                    // A subscription belongs to exactly one paired device.
                    for record in devices.devices.iter_mut() {
                        if record
                            .web_push
                            .as_ref()
                            .is_some_and(|known| known.endpoint == subscription.endpoint)
                        {
                            record.web_push = None;
                        }
                    }
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    record.last_seen_ms = crate::app_devices::now_ms();
                    record.web_push = Some(subscription.clone());
                    Ok(())
                })?;
                Ok(Some(wire::tagged("web_push_registered", &wire::Bare {})))
            }
            "web_push_unsubscribe" => {
                shared.store.update(|devices| {
                    if let Some(record) = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                    {
                        record.last_seen_ms = crate::app_devices::now_ms();
                        record.web_push = None;
                    }
                    Ok(())
                })?;
                Ok(Some(wire::tagged("web_push_unregistered", &wire::Bare {})))
            }
            "tasks" => Ok(Some(wire::tagged("tasks", &tasks(shared)))),
            "voice_start" | "voice_focus" | "voice_provider" | "voice_stop" => {
                handle_voice(shared, connection, kind, value)
            }
            "narrate" => {
                let narrate: wire::Narrate = read_frame(value, "Invalid narration")?;
                let request =
                    short_field(narrate.request.as_deref(), "Missing request ID")?.to_owned();
                let text = narrate.text.as_deref().context("Missing text")?;
                let narrator = shared
                    .narrator()
                    .context("No voice service is configured")?;
                // A rewrite reads the reply whole; otherwise only its prose is read.
                let text = if narrator.rewrites() {
                    text.to_owned()
                } else {
                    crate::narration::speakable(text)
                };
                ensure!(
                    !text.trim().is_empty(),
                    "This reply has nothing to read aloud"
                );
                ensure!(
                    text.chars().count() <= crate::narration::MAX_TEXT_CHARS,
                    "This reply is too long to read aloud"
                );
                spawn_narration(shared, narrator, connection, request, text)?;
                Ok(None)
            }
            // Words only: no agent, chat, or store gets the recording or its text.
            "transcribe" => {
                let transcribe: wire::Transcribe = read_frame(value, "Invalid recording")?;
                let request =
                    short_field(transcribe.request.as_deref(), "Missing request ID")?.to_owned();
                let data = transcribe.voice.data.as_deref().unwrap_or_default();
                let refused = (|| -> Result<Vec<u8>> {
                    ensure!(
                        data.len() <= TRANSCRIBE_BYTES.div_ceil(3) * 4,
                        "This recording is longer than a few words"
                    );
                    let bytes = STANDARD.decode(data).context("Invalid recording")?;
                    ensure!(
                        !bytes.is_empty() && bytes.len() <= TRANSCRIBE_BYTES,
                        "This recording is empty or longer than a few words"
                    );
                    Ok(bytes)
                })();
                let result = move |heard: Result<String>| {
                    let (text, message) = match heard {
                        Ok(text) => (Some(text), None),
                        Err(error) => (None, Some(format!("{error:#}"))),
                    };
                    wire::tagged(
                        "transcribe_result",
                        &wire::TranscribeResult {
                            request: request.to_owned(),
                            ok: text.is_some(),
                            text,
                            message,
                        },
                    )
                };
                let bytes = match refused {
                    Ok(bytes) => bytes,
                    Err(error) => return Ok(Some(result(Err(anyhow::anyhow!("{error}"))))),
                };
                spawn_reply(shared, connection, move |worker| {
                    result((|| -> Result<String> {
                        let client = client(worker)?;
                        let transcriber = vendetta_transcription::Worker::offered(
                            &client,
                            worker.control.clone(),
                            "messaging",
                        )?
                        .context("Voice needs transcription, which is not set up")?;
                        let heard = vendetta_transcription::Transcriber::transcribe_up_to(
                            &transcriber,
                            vendetta_transcription::Audio::from_bytes(bytes)?,
                            TRANSCRIBE_SECONDS,
                            &worker.stop,
                        )?;
                        Ok(heard.text.trim().to_owned())
                    })())
                })?;
                Ok(None)
            }
            "queue" => {
                let edit: wire::QueueEdit = read_frame(value, "Invalid queue edit")?;
                let request = edit.request.clone().unwrap_or_default();
                // The same edit again, after a dropped link: its first result.
                let recorded = !request.is_empty() && request.len() <= 64;
                if recorded
                    && let Some(crate::app::ledger::Outcome::Done { reply }) =
                        shared.hub.lock().command(device, &request)
                {
                    return Ok(Some(reply));
                }
                let topic = edit
                    .topic
                    .as_deref()
                    .context("Only agent chats have a queue")?;
                refuse_elsewhere(shared, topic)?;
                let id = edit
                    .id
                    .as_deref()
                    .map(str::parse::<u64>)
                    .transpose()
                    .context("Invalid queued message")?;
                let mentions = edit.mentions.as_deref().unwrap_or_default();
                let text = edit
                    .text
                    .as_deref()
                    .map(|text| with_references(shared, text, mentions, &[]))
                    .transpose()?;
                let mut state = shared.hub.lock();
                let added = state.edit_queue(
                    topic,
                    edit.action.as_deref().unwrap_or_default(),
                    id,
                    text.as_deref(),
                    edit.index
                        .as_ref()
                        .and_then(serde_json::Number::as_u64)
                        .map(|index| index as usize),
                )?;
                let reply = wire::tagged(
                    "queue_result",
                    &wire::QueueResult {
                        request: request.clone(),
                        ok: true,
                        id: added.map(|id| id.to_string()),
                    },
                );
                if recorded {
                    state.finish_command(device, &request, &reply);
                }
                drop(state);
                shared.hub.changed.notify_all();
                Ok(Some(reply))
            }
            "timer" => {
                cancel_timer(shared, connection, read_frame(value, "Invalid timer")?)?;
                Ok(None)
            }
            "page" => {
                let page: wire::PageRequest = read_frame(value, "Invalid page request")?;
                let request =
                    short_field(page.request.as_deref(), "Missing request ID")?.to_owned();
                let mut reply = wire::PageResult {
                    request,
                    ok: true,
                    data: None,
                    reason: None,
                    message: None,
                };
                match page_request(shared, connection, page.action.as_deref(), &page.args) {
                    Ok(data) => reply.data = data,
                    Err(error) => {
                        let (reason, message) = explain(&error);
                        reply.ok = false;
                        reply.reason = reason;
                        reply.message = Some(message);
                    }
                }
                Ok(Some(wire::tagged("page_result", &reply)))
            }
            "ui_open" => {
                ui::open(
                    shared,
                    connection,
                    read_frame(value, "Invalid page request")?,
                )?;
                Ok(None)
            }
            "ui_close" => {
                ui::close(
                    shared,
                    connection,
                    read_frame(value, "Invalid page request")?,
                )?;
                Ok(None)
            }
            "ui_keys" => {
                ui::keys(shared, connection, read_frame(value, "Invalid keys")?)?;
                Ok(None)
            }
            "ui_action" => {
                ui::action(shared, connection, read_frame(value, "Invalid action")?)?;
                Ok(None)
            }
            "people" | "sharing" | "projects" | "hosts" | "shares" | "jobs" | "workers" => {
                let frame: wire::ActionRequest = read_frame(value, "Invalid request")?;
                let request =
                    short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
                sharing::request(shared, connection, kind, request, frame)?;
                Ok(None)
            }
            "notes" => {
                let frame: wire::NotesRequest = read_frame(value, "Invalid request")?;
                let request =
                    short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
                notes::request(shared, connection, request, frame)?;
                Ok(None)
            }
            "schedule" | "task" | "agents" => {
                let frame: wire::ActionRequest = read_frame(value, "Invalid request")?;
                let request =
                    short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
                let action = frame.action.clone().unwrap_or_default();
                let args = &frame.args;
                if !changes(kind, &action) {
                    return command_request(
                        shared, connection, device, kind, request, &action, args, None,
                    );
                }
                // Mute is the owner's own; whatever else changes another
                // worker's chat is refused here, before it is recorded.
                if kind == "agents" && action != "mute" {
                    for topic in named_chats(args) {
                        refuse_elsewhere(shared, topic)?;
                    }
                    if let Some(key) = args["conversation_key"].as_str() {
                        refuse_elsewhere_key(shared, key)?;
                    }
                }
                // The same request again, after a dropped link: its first
                // result, or that once it ends; it runs once.
                let before = shared.hub.lock().command(device, &request);
                match before {
                    Some(crate::app::ledger::Outcome::Done { reply }) => {
                        let mut reply = reply;
                        reply["request"] = json!(request);
                        return Ok(Some(reply));
                    }
                    Some(crate::app::ledger::Outcome::Running { .. }) => {
                        shared
                            .hub
                            .lock()
                            .await_command(device, &request, connection);
                        return Ok(None);
                    }
                    _ => {}
                }
                shared.hub.lock().record_command(
                    device,
                    &request,
                    crate::app::ledger::Outcome::Running {
                        reply: format!("{kind}_result"),
                        action: action.clone(),
                    },
                )?;
                let recorded = (device.to_owned(), request.clone());
                let answer = command_request(
                    shared,
                    connection,
                    device,
                    kind,
                    request.clone(),
                    &action,
                    args,
                    Some(recorded),
                );
                let mut state = shared.hub.lock();
                match &answer {
                    // Answered at once: its answer is its result.
                    Ok(Some(reply)) => state.finish_command(device, &request, reply),
                    // Running: it records its own result once it ends.
                    Ok(None) => {}
                    // Refused before it ran: it may go again.
                    Err(_) => state.forget_command(device, &request),
                }
                answer
            }
            _ => bail!("Unsupported request"),
        }
    })();
    match result {
        Ok(reply) => reply,
        // Busy ran nothing, so a client may ask again; any other refusal is final.
        Err(error) => {
            let (reason, message) = explain(&error);
            Some(wire::tagged(
                "error",
                &wire::ErrorFrame {
                    code: if error.is::<Busy>() {
                        wire::ErrorCode::Busy
                    } else {
                        wire::ErrorCode::Request
                    },
                    request: Some(kind.to_owned()),
                    // As sent, though the frame may not read as its type.
                    id: Some(value["request"].clone()),
                    reason,
                    message,
                },
            ))
        }
    }
}

/// Whether a `schedule`, `task`, or `agents` request changes something, so
/// the same one again after a dropped link must answer its first result
/// rather than run twice. Reads run again.
fn changes(kind: &str, action: &str) -> bool {
    match kind {
        "schedule" => !matches!(action, "list" | "history" | "preview"),
        "agents" => !matches!(
            action,
            "projects"
                | "options"
                | "history"
                | "project_colors"
                | "project_files"
                | "info"
                | "commands"
                | "team_choices"
        ),
        _ => true,
    }
}

/// One `schedule`, `task`, or `agents` request; `recorded`, its device and
/// ID when it changes something, gets the result of one that runs on.
#[allow(clippy::too_many_arguments)]
fn command_request(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    kind: &str,
    request: String,
    action: &str,
    args: &Value,
    recorded: Option<(String, String)>,
) -> Result<Option<Value>> {
    if kind == "agents" && action == "restart" {
        let conversation = stop_args(shared, args, "restart")?;
        let force = args["force"] == true;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| restart_agent(worker, &conversation, force),
        )?;
        return Ok(None);
    }
    if kind == "agents" && matches!(action, "stop" | "force_stop" | "interrupt") {
        let conversation = stop_args(shared, args, &action.replace('_', " "))?;
        let topic = args["topic"].as_str().map(str::to_owned);
        let action_name = action.to_owned();
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| {
                if action_name == "stop" {
                    stop_agent(worker, &conversation)
                } else if action_name == "force_stop" {
                    force_stop_agent(worker, &conversation)
                } else {
                    let done = interrupt_turn(worker, &conversation)?;
                    // The chat keeps where its turn was cut short, for every device and reload.
                    let mut state = worker.hub.lock();
                    if state.mark_interrupted(&topic) {
                        drop(state);
                        worker.hub.changed.notify_all();
                    }
                    Ok(done)
                }
            },
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "mute" {
        let arguments = mute_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| mute(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "ephemeral" {
        let arguments = ephemeral_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| ephemeral(worker, arguments),
        )?;
        return Ok(None);
    }
    // A new agent's chat opens at once; a terminal window's agent
    // has none and is the worker's reply alone.
    if kind == "agents" && action == "create" && args["placement"] != "terminal" {
        let owner = shared.clone();
        let device = device.to_owned();
        let args = args.clone();
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |_| starting::create(&owner, &device, &args),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "retry" {
        let retried = starting::retry(shared, args)?;
        return Ok(Some(agents_answer(request, action, json!(retried))));
    }
    if kind == "agents"
        && action == "delete"
        && let Some(topic) = args["topic"].as_str()
        && starting::starting_chat(shared, topic)
    {
        let deleted = starting::delete_starting(shared, topic)?;
        return Ok(Some(agents_answer(request, action, json!(deleted))));
    }
    if kind == "agents" && action == "delete" {
        let conversation = chat_or_key(shared, args, "delete")?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| delete_agent(worker, &conversation),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "keep" {
        let arguments = keep_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action.to_owned(),
            move |worker| keep(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "avatar" {
        set_avatar(shared, args)?;
        return Ok(Some(agents_answer(request, action, json!({}))));
    }
    let (method, arguments) = if kind == "schedule" {
        schedule_call(action, args)?
    } else if kind == "agents" && action == "rename" {
        ("rename_agent", rename_args(shared, args)?)
    } else if kind == "agents" && action == "assign" {
        ("assign_agents", assign_args(shared, args)?)
    } else if kind == "agents" && action == "release" {
        ("release_agents", release_args(shared, args)?)
    } else if kind == "agents" && action == "managers" {
        ("set_managers", managers_args(shared, args)?)
    } else if kind == "agents" && action == "create" {
        ("create_agent", create_args(shared, args)?)
    } else if kind == "agents" && action == "info" {
        ("agent_info", info_args(shared, args)?)
    } else if kind == "agents" && action == "commands" {
        ("agent_commands", info_args(shared, args)?)
    } else if kind == "agents" && action == "set_choice" {
        ("set_agent_choice", set_choice_args(shared, args)?)
    } else if kind == "agents" && action == "team_choices" {
        ("team", team_args(shared, args)?)
    } else if kind == "agents" && action == "set_team_choice" {
        ("set_team_choice", set_team_choice_args(shared, args)?)
    } else if kind == "agents" {
        agents_call(action, args)?
    } else {
        ensure!(
            shared.tasks.load(Ordering::Relaxed),
            "No plugin serves tasks"
        );
        ensure!(action == "mutate", "Unsupported task action");
        (
            "service_call",
            tasks_call(vendetta_protocol::tasks::TASK_MUTATE, args.clone()),
        )
    };
    // A read whose last answer the client holds names that answer's etag.
    let etag = args["etag"]
        .as_str()
        .filter(|_| !changes(kind, action))
        .map(str::to_owned);
    let mut arguments = arguments;
    if let Some(fields) = arguments.as_object_mut() {
        fields.remove("etag");
    }
    spawn_call(
        shared,
        connection,
        recorded,
        kind,
        request,
        action.to_owned(),
        method,
        arguments,
        etag,
    )?;
    Ok(None)
}

/// A read's answer for a client that keeps the last one and named its `held`
/// etag (empty for none): `{etag, value}`, or `{etag, unchanged: true}` when
/// it is that answer again. A history read after each chat's state change
/// then costs ~60 B, not ~30 KB.
pub(super) fn tagged_answer(held: &str, value: Value) -> Value {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(value.to_string().as_bytes());
    let etag: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if etag == held {
        json!({"etag": etag, "unchanged": true})
    } else {
        json!({"etag": etag, "value": value})
    }
}

/// An `agents` request answered at once.
fn agents_answer(request: String, action: &str, value: Value) -> Value {
    wire::tagged(
        "agents_result",
        &wire::ActionResult {
            request,
            action: action.to_owned(),
            ok: true,
            value: Some(value),
            ..Default::default()
        },
    )
}

/// One page action: `pin {topic, blob}` and `unpin {topic, page}` change a
/// chat's pins, and every device gets its `topic` event; `open {page}`
/// answers with the page's current blob, title, and chat; `home_pin {page}`
/// and `home_unpin {page}` change the owner's Home Screen pins, and every
/// device gets the `home` event; `load {blob}` and
/// `save {blob, data}` read and replace the page's saved JSON, `load`
/// answering with the saved value or `null`; `watch {blob}` and `unwatch
/// {page}` follow its changes (`page_state`).
pub(super) fn page_request(
    shared: &Shared,
    connection: u64,
    action: Option<&str>,
    args: &wire::PageArgs,
) -> Result<Option<Value>> {
    let text = |key: &str| {
        match key {
            "topic" => args.topic.as_deref(),
            "blob" => args.blob.as_deref(),
            _ => args.page.as_deref(),
        }
        .with_context(|| format!("Missing {key}"))
    };
    match action {
        Some("pin") => {
            shared.hub.lock().pin_page(text("topic")?, text("blob")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("unpin") => {
            shared
                .hub
                .lock()
                .unpin_page(text("topic")?, text("page")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("home_pin") => {
            shared.hub.lock().pin_home(text("page")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("home_unpin") => {
            shared.hub.lock().unpin_home(text("page")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("open") => shared.hub.lock().open_page(text("page")?).map(Some),
        Some("load") => {
            let pages = shared.hub.lock().pages.clone();
            crate::app::load_page_state(&pages, text("blob")?).map(Some)
        }
        Some("save") => {
            let pages = shared.hub.lock().pages.clone();
            let data = args.data.as_ref().context("Missing data")?;
            let blob = text("blob")?;
            super::page_state::save(shared, connection, blob, data, || {
                crate::app::save_page_state(&pages, blob, data)
            })?;
            Ok(None)
        }
        Some("watch") => super::page_state::watch(shared, connection, text("blob")?).map(Some),
        Some("unwatch") => {
            super::page_state::unwatch(shared, connection, text("page")?);
            Ok(None)
        }
        _ => bail!("Unsupported page action"),
    }
}

/// The shared control connection, reopened after it closes.
/// A send's page marks, checked against the pages as the worker has them.
pub(super) fn page_marks(
    shared: &Shared,
    marks: Option<Vec<wire::PageMark>>,
) -> Result<Option<crate::page_marks::Resolved>> {
    let marks = crate::page_marks::from_send(marks)?;
    if marks.is_empty() {
        return Ok(None);
    }
    let client = client(shared)?;
    crate::page_marks::resolve(&marks, |plugin, page| {
        let value = client.call_timeout(
            "ui_page",
            json!({"plugin": plugin, "page": page}),
            CALL_TIMEOUT,
        )?;
        Ok(serde_json::from_value(value)?)
    })
    .map(Some)
}

/// A chat's slash commands: the agent's, less those this router handles
/// itself, and the router's own that work from the app.
pub(super) fn chat_commands(value: &Value, harnesses: &[wire::Harness]) -> Value {
    let agent = value["commands"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let provider = value["provider"].as_str().unwrap_or_default();
    let capabilities = harnesses
        .iter()
        .find(|harness| harness.id == provider)
        .map_or(&[][..], |harness| harness.capabilities.as_slice());
    json!({
        "live": value["live"].as_bool().unwrap_or(false),
        "commands": crate::router::commands::app_commands(capabilities, agent),
    })
}

/// Runs one scheduler or hub call off the connection thread and answers that
/// connection alone. A call is sent once: a reply lost after the request went
/// out is reported as uncertain, and the owner decides what happens next.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_call(
    shared: &Arc<Shared>,
    connection: u64,
    recorded: Option<(String, String)>,
    kind: &str,
    request: String,
    action: String,
    method: &'static str,
    arguments: Value,
    etag: Option<String>,
) -> Result<()> {
    let timeout =
        if method == "run_schedule" || (method == "create_agent" && arguments["manager"] == true) {
            RUN_TIMEOUT
        } else {
            CALL_TIMEOUT
        };
    // A new manager's brief waits for it to take input; on a connection of
    // its own, so the app's other calls do not wait behind it.
    let alone = method == "create_agent" && arguments["manager"] == true;
    spawn_request_as(
        shared,
        connection,
        recorded,
        kind,
        request,
        action,
        move |worker| {
            let mut value = if alone {
                vendetta_protocol::Client::connect(&worker.control, "messaging")?
                    .call_timeout(method, arguments, timeout)?
            } else {
                client(worker)?.call_timeout(method, arguments, timeout)?
            };
            if method == "schedule_history" {
                link_chats(
                    worker,
                    &mut value["history"],
                    |run| &run["receipt"]["conversation_key"],
                );
            } else if method == "list_history" {
                link_chats(
                    worker,
                    &mut value["entries"],
                    |entry| &entry["conversation_key"],
                );
                worker.hub.lock().history_avatars(&mut value["entries"]);
                value = json!({"entries": history_entries(&value["entries"])});
            } else if method == "list_projects" {
                let mut projects = projects(&value);
                {
                    let state = worker.hub.lock();
                    if let Some(own) = state.own_worker() {
                        super::projections::name_places(
                            &mut projects,
                            &own.name,
                            &state.worker_names,
                        );
                    }
                }
                worker.hub.lock().set_projects(&projects)?;
                worker.hub.changed.notify_all();
                value = json!(projects);
            } else if method == "launch_options" {
                value = json!(
                    serde_json::from_value::<wire::LaunchOptions>(value)
                        .context("Invalid launch options")?
                );
            } else if method == "agent_commands" {
                let harnesses = worker.hub.lock().harnesses.clone();
                value = chat_commands(&value, &harnesses);
            } else if method == "set_agent_choice" {
                // A refusal says why in the owner's words; nothing changed.
                if value["changed"] != true {
                    bail!(
                        "{}",
                        value["message"]
                            .as_str()
                            .unwrap_or("The agent's model and effort could not be changed.")
                    );
                }
                value = json!(
                    serde_json::from_value::<wire::AgentChoiceChange>(value)
                        .context("Invalid model change")?
                );
            } else if method == "team" || method == "set_team_choice" {
                value = json!(
                    serde_json::from_value::<wire::TeamChoices>(
                        json!({"choices": value["choices"]})
                    )
                    .context("Invalid team choices")?
                );
            } else if method == "project_colors" {
                value = json!(project_colors(&value));
            }
            Ok(match etag {
                Some(held) => tagged_answer(&held, value),
                None => value,
            })
        },
    )
}

/// Runs one request's `work` off the connection thread and answers that
/// connection alone with `{kind}_result`. An error marked
/// `vendetta_protocol::Uncertain` reached the core with an unknown outcome:
/// it is reported as uncertain, never retried, and the control connection is
/// reopened for the next request.
pub(super) fn spawn_request(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    spawn_request_as(shared, connection, None, kind, request, action, work)
}

/// [`spawn_request`] for a command `recorded` under its device and ID: its
/// reply is recorded too, and goes to each connection that sent it again.
pub(super) fn spawn_request_as(
    shared: &Arc<Shared>,
    connection: u64,
    recorded: Option<(String, String)>,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let reply_type = format!("{kind}_result");
    spawn_reply(shared, connection, move |worker| {
        let payload = request_reply(worker, reply_type, request, action, work);
        if let Some((device, id)) = recorded {
            let mut state = worker.hub.lock();
            state.finish_command(&device, &id, &payload);
            drop(state);
            worker.hub.changed.notify_all();
        }
        payload
    })
}

fn request_reply(
    worker: &Shared,
    reply_type: String,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value>,
) -> Value {
    let mut result = wire::ActionResult {
        request,
        action,
        ..Default::default()
    };
    match work(worker) {
        Ok(value) => {
            result.ok = true;
            result.value = Some(value);
        }
        Err(error) => {
            let uncertain = error
                .downcast_ref::<vendetta_protocol::Uncertain>()
                .is_some();
            if uncertain {
                forget_client(worker);
            }
            let (reason, message) = explain(&error);
            result.uncertain = Some(uncertain);
            result.reason = reason;
            result.message = Some(message);
        }
    }
    wire::tagged(&reply_type, &result)
}

/// A failure's `reason` and `message`: for a sandbox refusal its reason with
/// the worker's sentence as the message, else no reason.
pub(super) fn explain(error: &anyhow::Error) -> (Option<wire::Refusal>, String) {
    let text = error.to_string();
    match wire::Refusal::parse(&text) {
        Some((reason, sentence)) => (Some(reason), sentence.to_owned()),
        None => (None, text),
    }
}

pub(super) type Call = Box<dyn FnOnce(&Shared) -> Value + Send>;

/// Request calls: those running, at most [`MAX_CALLS`], and those waiting
/// their turn in order, at most [`MAX_WAITING`].
#[derive(Default)]
pub(super) struct Calls {
    pub(super) running: usize,
    pub(super) waiting: VecDeque<(u64, Call)>,
}

/// Refused only when the queue is full: the request ran nothing, and a client
/// may ask again. Sent as an `error` with `code: "busy"`.
#[derive(Debug)]
pub(super) struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Too many requests at once; try again shortly")
    }
}

impl std::error::Error for Busy {}

/// Runs `work` off the connection thread, among at most [`MAX_CALLS`] at
/// once, else after those queued before it, and answers that connection
/// alone with what it returns. A closed connection's queued calls never run.
pub(super) fn spawn_reply(
    shared: &Arc<Shared>,
    connection: u64,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
    if calls.running >= MAX_CALLS {
        let mine = calls
            .waiting
            .iter()
            .filter(|(id, _)| *id == connection)
            .count();
        if calls.waiting.len() >= MAX_WAITING || mine >= MAX_WAITING_PER_CONNECTION {
            return Err(Busy.into());
        }
        calls.waiting.push_back((connection, Box::new(work)));
        return Ok(());
    }
    calls.running += 1;
    drop(calls);
    let worker = shared.clone();
    let first: Call = Box::new(work);
    let spawned = thread::Builder::new()
        .name("app-call".into())
        .spawn(move || run_calls(&worker, connection, first));
    if spawned.is_err() {
        shared
            .calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .running -= 1;
        bail!("Could not start the request");
    }
    Ok(())
}

/// Runs a call, then each waiting one in turn, until none waits.
pub(super) fn run_calls(shared: &Shared, connection: u64, call: Call) {
    let mut next = Some((connection, call));
    while let Some((connection, call)) = next.take() {
        // A connection that closed while its call waited has nobody to answer.
        if shared.hub.lock().is_open(connection) {
            let payload = call(shared);
            // A call that answered on its own, in order with what follows, returns null.
            if !payload.is_null() {
                shared.hub.lock().reply(connection, payload);
            }
            shared.hub.changed.notify_all();
        }
        let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
        next = calls.waiting.pop_front();
        if next.is_none() {
            calls.running -= 1;
        }
    }
}

/// The owner cancels a running timer the chat shows: the worker cancels its
/// alert, and the chat's `edit` follows from the router. One that rang or was
/// cancelled is refused, as is one not shown in the chat a request names.
pub(super) fn cancel_timer(
    shared: &Arc<Shared>,
    connection: u64,
    timer: wire::TimerRequest,
) -> Result<()> {
    let request = short_field(timer.request.as_deref(), "Missing request ID")?.to_owned();
    let result = |request: &str, message: Option<String>| {
        wire::tagged(
            "timer_result",
            &wire::TimerResult {
                request: request.to_owned(),
                ok: message.is_none(),
                message,
            },
        )
    };
    let refuse = |message: String| {
        shared
            .hub
            .lock()
            .reply(connection, result(&request, Some(message)));
        shared.hub.changed.notify_all();
        Ok(())
    };
    if timer.action.as_deref() != Some("cancel") {
        return refuse("Unsupported timer action".into());
    }
    let Some(id) = timer.id.as_deref().and_then(|id| id.parse::<u64>().ok()) else {
        return refuse("Invalid timer".into());
    };
    let shown = shared.hub.lock().timer(id);
    let chat = timer.topic.map(Some);
    match shown {
        Some((topic, _, _)) if chat.as_ref().is_some_and(|chat| *chat != topic) => {
            return refuse("That timer is not in this chat".into());
        }
        Some((_, _, wire::TimerState::Running)) => {}
        Some((_, _, wire::TimerState::Done)) => return refuse("That timer already rang".into()),
        Some((_, _, wire::TimerState::Cancelled)) => {
            return refuse("That timer was already cancelled".into());
        }
        None => return refuse("That timer is not in any chat".into()),
    }
    let answer = request.clone();
    spawn_reply(shared, connection, move |worker| {
        let message = match client(worker)
            .and_then(|client| client.call_timeout("cancel_alert", json!({"id": id}), CALL_TIMEOUT))
        {
            Ok(_) => None,
            Err(error) if vendetta_protocol::uncertain(&error) => {
                forget_client(worker);
                Some(
                    "The cancel's outcome is unknown; check the timer before trying again."
                        .to_owned(),
                )
            }
            Err(error) => Some(error.to_string()),
        };
        result(&answer, message)
    })
}

/// Reads text aloud with the configured voice service, off the connection
/// thread, and answers that connection alone with each piece's audio as it
/// is ready; a closed connection ends the reading.
pub(super) fn spawn_narration(
    shared: &Arc<Shared>,
    narrator: Arc<crate::narration::Narrator>,
    connection: u64,
    request: String,
    text: String,
) -> Result<()> {
    if shared.narrations.fetch_add(1, Ordering::AcqRel) >= MAX_NARRATIONS {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        return Err(Busy.into());
    }
    let worker = shared.clone();
    let spawned = thread::Builder::new()
        .name("app-narration".into())
        .spawn(move || {
            let mut parts = 0;
            let result = narrator.narrate(&text, &worker.stop, &mut |audio, length| {
                let part = wire::tagged(
                    "narration_part",
                    &wire::NarrationPart {
                        request: request.clone(),
                        index: parts,
                        mime: audio.mime.to_string(),
                        data: STANDARD.encode(&audio.bytes),
                        length: (length * 10.0).round() / 10.0,
                    },
                );
                ensure!(worker.hub.lock().reply(connection, part), "The app left");
                worker.hub.changed.notify_all();
                parts += 1;
                Ok(())
            });
            let (parts, message) = match result {
                Ok(()) => (Some(parts), None),
                Err(error) => (None, Some(error.to_string())),
            };
            let payload = wire::tagged(
                "narration_result",
                &wire::NarrationResult {
                    ok: message.is_none(),
                    request,
                    parts,
                    message,
                },
            );
            worker.hub.lock().reply(connection, payload);
            worker.hub.changed.notify_all();
            worker.narrations.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        bail!("Could not start the request");
    }
    Ok(())
}

#[cfg(test)]
mod schema_tests {
    /// The app protocol's schema lists every request `handle` answers, and
    /// only those, with `pair` and `hello`, which open a connection.
    #[test]
    fn the_schema_lists_every_request() {
        let source = include_str!("handle.rs");
        let start = source.find("match kind {").unwrap();
        let mut handled = vec!["pair".to_owned(), "hello".to_owned()];
        for line in source[start..].lines().skip(1) {
            if line.starts_with("        }") {
                break;
            }
            if let Some(arm) = line.strip_prefix("            ") {
                let head = arm.split("=>").next().unwrap_or_default();
                if head.starts_with('"') {
                    handled.extend(head.split('"').skip(1).step_by(2).map(str::to_owned));
                }
            }
        }
        handled.sort();
        let mut listed: Vec<String> = vendetta_app_wire::schema::REQUESTS
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
        listed.sort();
        assert_eq!(handled, listed, "vendetta_app_wire::schema::REQUESTS");
    }
}
