//! Per-frame request handlers dispatched from [`super::handle`].
use super::super::*;
use super::commands::{ActionCall, command_request, page_marks, page_request};
use super::{
    MAX_READS, TRANSCRIBE_BYTES, TRANSCRIBE_SECONDS, explain, read_frame, short_field,
    spawn_agent_jobs, spawn_narration, spawn_reply, spawn_tool_detail,
};
use crate::app::live_log::ReadTo;
use sha2::Digest;

pub(super) fn handle_get_message(shared: &Shared, value: &Value) -> Result<Option<Value>> {
    let request: wire::GetMessage = read_frame(value, "Invalid message request")?;
    ensure!(
        !request.id.is_empty() && request.id.len() <= 64,
        "Missing message ID"
    );
    Ok(Some(
        shared.hub.lock().message_copy(request.topic, &request.id),
    ))
}

/// Checked here, read when it is sent (`when_sent`).
pub(super) fn handle_older(
    shared: &Shared,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let request: wire::Older = read_frame(value, "Invalid older request")?;
    ensure!(
        !request.request.is_empty() && request.request.len() <= 64 && request.before.len() <= 64,
        "Missing request ID, or a message ID too long"
    );
    let mut hub = shared.hub.lock();
    hub.reply(connection, value.clone());
    Ok(None)
}

pub(super) fn handle_tool_detail(
    shared: &Arc<Shared>,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let request: wire::ToolDetailRequest = read_frame(value, "Invalid tool detail request")?;
    ensure!(
        !request.request.is_empty()
            && request.request.len() <= 64
            && !request.key.is_empty()
            && request.key.len() <= 32
            && request.key.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "Missing request or tool key"
    );
    // Read from the transcript when asked, held nowhere, on a thread of its own.
    let wire::ToolDetailRequest {
        request,
        topic,
        key,
    } = request;
    spawn_tool_detail(shared, connection, request, topic, key)?;
    Ok(None)
}

pub(super) fn handle_agent_jobs(
    shared: &Arc<Shared>,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let request: wire::AgentJobsRequest = read_frame(value, "Invalid jobs request")?;
    ensure!(
        !request.request.is_empty()
            && request.request.len() <= 64
            && request.job.as_ref().is_none_or(|job| {
                !job.is_empty() && job.len() <= 128 && !job.chars().any(char::is_control)
            }),
        "Missing request or job"
    );
    spawn_agent_jobs(shared, connection, request)?;
    Ok(None)
}

pub(super) fn handle_send(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let send: wire::SendRequest = read_frame(value, "Invalid send")?;
    let client_id = short_field(send.client_id.as_deref(), "Missing client message ID")?.to_owned();
    if let Some(group) = groups::written_to(shared, send.topic.as_deref()) {
        return groups::send(shared, connection, device, (group, client_id), send);
    }
    // The same send again, after a dropped link: its first result, run once.
    use crate::app::ledger::{Outcome, UNSURE};
    let known = shared.hub.lock().command(device, &client_id);
    let known = match known {
        Some(Outcome::Sent { message, outcome }) => Some((message, outcome)),
        Some(Outcome::Queued { message, .. }) => Some((message, None)),
        // One it lost runs again.
        Some(_) => None,
        None => {
            let paired_ms = shared.store.paired_ms(device);
            let hub = shared.hub.lock();
            let forgotten =
                (send.ago_ms).is_some_and(|ago_ms| hub.may_have_arrived(paired_ms, ago_ms));
            // Its chat may still know what the ledger does not.
            let sent = forgotten.then(|| hub.sent_as(&client_id)).flatten();
            if forgotten && sent.is_none() {
                return Ok(Some(wire::tagged(
                    "send_failed",
                    &wire::SendFailed {
                        client_id,
                        reason: None,
                        unsure: true,
                        message: UNSURE.to_owned(),
                    },
                )));
            }
            sent
        }
    };
    if let Some((id, outcome)) = known {
        return Ok(Some(wire::tagged(
            "sent",
            &wire::Sent {
                client_id,
                id,
                outcome,
            },
        )));
    }
    let outcome = (|| -> Result<String> {
        let topic = send.topic.clone();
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
            .and_then(|_| super::super::watchers::feed_notice(shared));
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
        let row = (send.reply_to.as_deref())
            .and_then(|target| target.rsplit_once('.'))
            .map(|(chat, key)| live_log::replied_to(shared, topic.as_deref(), chat, key))
            .transpose()?;
        // One that names no row names a message.
        let reply_to = match row {
            Some(_) => send.reply_to,
            None => send.reply_to.map(|id| {
                let state = shared.hub.lock();
                state.reply_target(&topic, id)
            }),
        };
        let input = OwnerInput {
            client_id: client_id.clone(),
            device: Some(device.to_owned()),
            topic,
            text: send
                .text
                .as_deref()
                .filter(|text| !text.trim().is_empty())
                .map(|text| with_references(shared, text, mentions, &kinds))
                .transpose()?,
            reply_to,
            progress_item: send.progress_item,
            attachments,
            page: send.page,
            marks,
            page_marks: page_marks(shared, send.page_marks)?,
            preamble,
            postscript,
        };
        shared.hub.submit_reply(input, row)
    })();
    Ok(Some(match outcome {
        Ok(id) => wire::tagged(
            "sent",
            &wire::Sent {
                client_id,
                id,
                outcome: None,
            },
        ),
        Err(error) => {
            let (reason, message) = explain(&error);
            wire::tagged(
                "send_failed",
                &wire::SendFailed {
                    client_id,
                    reason,
                    unsure: false,
                    message,
                },
            )
        }
    }))
}

pub(super) fn handle_upload(
    shared: &Shared,
    device: &str,
    kind: &str,
    value: &Value,
) -> Result<Option<Value>> {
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

pub(super) fn handle_press(
    shared: &Shared,
    connection: u64,
    device: &str,
    value: &Value,
) -> Result<Option<Value>> {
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

pub(super) fn handle_read(shared: &Shared, value: &Value) -> Result<Option<Value>> {
    let read: wire::ReadRequest = read_frame(value, "Invalid read marker")?;
    let marker = |mark: &wire::ReadMark| {
        let row = live_log::row_read(shared, mark);
        let upto = match &mark.upto {
            Some(id) => id.parse().ok(),
            // A device that holds none of its messages.
            None => mark.n.map(|_| 0),
        };
        anyhow::Ok(ReadTo {
            topic: mark.topic.clone(),
            upto: upto.context("Invalid read marker")?,
            row,
        })
    };
    // One chat, or `reads`: many at once, as a project's Mark as read.
    let reads = match &read.reads {
        Some(list) => {
            ensure!(
                list.len() <= MAX_READS,
                "Too many chats to mark read at once"
            );
            list.iter().map(marker).collect::<Result<Vec<_>>>()?
        }
        None => vec![marker(&wire::ReadMark {
            topic: read.topic,
            upto: read.upto,
            n: read.n,
            log_chat: read.log_chat,
        })?],
    };
    shared.hub.lock().read_to(&reads)?;
    shared.hub.changed.notify_all();
    Ok(None)
}

pub(super) fn handle_fetch(shared: &Shared, value: &Value) -> Result<Option<Value>> {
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
    // A picture the worker drew, named by the SHA-256 of its bytes: any it
    // holds, as every device's rows name them; its bytes never change.
    if crate::app::is_picture(id) {
        let png = client(shared)?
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

pub(super) fn handle_media(shared: &Shared, device: &str, value: &Value) -> Result<Option<Value>> {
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

pub(super) fn handle_command(
    shared: &Shared,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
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

pub(super) fn handle_live_diffs(
    shared: &Shared,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let diffs: wire::LiveDiffs = read_frame(value, "Invalid live_diffs")?;
    let on = diffs.on.context("Say whether live edits are on")?;
    let mut state = shared.hub.lock();
    let was = state.live_diffs(connection);
    state.set_live_diffs(connection, on);
    // Turned on: what the running turns hold, which it was not sent. The
    // session reads it when it sends, so no later change is overtaken.
    if on && !was {
        state.reply(connection, json!({"type": super::HELD_EDITS}));
    }
    drop(state);
    shared.hub.changed.notify_all();
    Ok(None)
}

pub(super) fn handle_push_token(
    shared: &Shared,
    device: &str,
    value: &Value,
) -> Result<Option<Value>> {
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

pub(super) fn handle_live(shared: &Shared, device: &str, value: &Value) -> Result<Option<Value>> {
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

pub(super) fn handle_web_push_subscribe(
    shared: &Shared,
    device: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let key = shared
        .web_push_key
        .as_deref()
        .context("Web push is off on this server")?;
    let subscribe: wire::WebPushSubscribe = read_frame(value, "Invalid push subscription")?;
    // A subscription made with an older key would only be refused.
    ensure!(
        subscribe.key.as_deref() == Some(key),
        "The subscription is for another server key"
    );
    let mut subscription = crate::web_push::Subscription::parse(&subscribe.subscription)?;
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

pub(super) fn handle_web_push_unsubscribe(shared: &Shared, device: &str) -> Result<Option<Value>> {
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

pub(super) fn handle_narrate(
    shared: &Arc<Shared>,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let narrate: wire::Narrate = read_frame(value, "Invalid narration")?;
    let request = short_field(narrate.request.as_deref(), "Missing request ID")?.to_owned();
    let text = narrate.text.as_deref().context("Missing text")?;
    let narrator = shared.narrator().ok_or_else(|| {
        let away = shared.narration_away();
        anyhow::anyhow!(away.unwrap_or_else(|| "No voice service is configured".to_owned()))
    })?;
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

pub(super) fn handle_transcribe(
    shared: &Arc<Shared>,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let transcribe: wire::Transcribe = read_frame(value, "Invalid recording")?;
    let request = short_field(transcribe.request.as_deref(), "Missing request ID")?.to_owned();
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
            Err(error) => {
                let raw = format!("{error:#}");
                let clean = raw
                    .strip_prefix("worker_unreachable: ")
                    .unwrap_or(&raw)
                    .to_owned();
                (None, Some(clean))
            }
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
            .ok_or_else(|| {
                let away = worker.transcription_away();
                anyhow::anyhow!(away.unwrap_or_else(|| {
                    "Voice needs transcription, which is not set up".to_owned()
                }))
            })?;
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

pub(super) fn handle_queue(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let edit: wire::QueueEdit = read_frame(value, "Invalid queue edit")?;
    let device = device.to_owned();
    let lane = super::calls::Lane::of(format!("queue {device}"));
    super::calls::spawn_in(shared, connection, Some(lane), true, move |shared| {
        let request = edit.request.clone().unwrap_or_default();
        // The same edit again, after a dropped link: its first result.
        let recorded = !request.is_empty() && request.len() <= 64;
        if recorded
            && let Some(crate::app::ledger::Outcome::Done { reply }) =
                shared.hub.lock().command(&device, &request)
        {
            return reply;
        }
        let id = match edit_queue(shared, &device, &edit) {
            Ok(id) => id,
            Err(error) => return super::refused("queue", request.into(), &error),
        };
        let ok = true;
        let result = wire::QueueResult { request, ok, id };
        let reply = wire::tagged("queue_result", &result);
        if recorded {
            let mut state = shared.hub.lock();
            state.finish_command(&device, &result.request, &reply);
        }
        reply
    })?;
    Ok(None)
}

/// Has the worker of the chat's agent change its queue; the id of a message added.
fn edit_queue(shared: &Shared, device: &str, edit: &wire::QueueEdit) -> Result<Option<String>> {
    const UNDONE: &str = "Nothing was queued.";
    let topic = (edit.topic.as_deref()).context("Only agent chats have a queue")?;
    let action = edit.action.as_deref().unwrap_or_default();
    let mentions = edit.mentions.as_deref().unwrap_or_default();
    let text = (edit.text.as_deref())
        .map(|text| with_references(shared, text, mentions, &[]))
        .transpose()?;
    let client = connections::client(shared)?;
    let call = |method: &str, args: Value| client.call_timeout(method, args, CALL_TIMEOUT);
    if action == "add" {
        let conversation = agents::chat_conversation(shared, topic)?
            .context("The chat is still starting. Queue the message once its agent works.")?;
        let (agent, _) = agents::listed_agent(&client, &conversation, UNDONE)?;
        let name = [device, edit.request.as_deref().unwrap_or_default()].join(" ");
        let name = sha2::Sha256::digest(name.as_bytes());
        let request = format!("queue-{}", crate::media_store::hex(&name[..16]));
        let text = text.context("Missing message text")?;
        let sent = call(
            "send_message",
            json!({"id": agent, "text": text, "request": request, "after_turn": true}),
        )?;
        if sent["submitted"] != true {
            let why = vendetta_protocol::InputBlockReason::told(&sent);
            bail!("{}", why.unwrap_or(UNDONE));
        }
        return Ok(Some(request));
    }
    let state = shared.hub.lock();
    // The whole queue is named by any message in it.
    let first = || state.queue(topic).items.first().map(|item| item.id.clone());
    let id = edit.id.clone().or_else(first).context(GONE)?;
    let prompt = state.queued_prompt(topic, &id);
    drop(state);
    let index = edit.index.as_ref().and_then(serde_json::Number::as_u64);
    let changed = match action {
        "edit" => call("edit_prompt", json!({"prompt": prompt, "text": text}))?,
        "remove" => call("cancel_prompt", json!({"prompt": prompt}))?,
        "move" | "pause" | "resume" | "again" | "clear" => call(
            "queue_prompt",
            json!({"prompt": prompt, "action": action, "to": index.unwrap_or(0)}),
        )?,
        _ => bail!("Unsupported queue action"),
    };
    let done = changed["edited"] == true || changed["cancelled"] == true;
    ensure!(done, GONE);
    Ok(None)
}

const GONE: &str = "That queued message was already sent or removed";

pub(super) fn handle_page(
    shared: &Arc<Shared>,
    connection: u64,
    value: &Value,
) -> Result<Option<Value>> {
    let page: wire::PageRequest = read_frame(value, "Invalid page request")?;
    let request = short_field(page.request.as_deref(), "Missing request ID")?.to_owned();
    // Another worker or a sandbox is asked off this connection's thread.
    if super::super::fleet_pages::save(shared, connection, &request, &page)? {
        return Ok(None);
    }
    match super::super::fleet_pages::call(shared, connection, &page) {
        Ok(None) => {}
        Ok(Some(call)) => {
            let own = shared.clone();
            spawn_reply(shared, connection, move |_| page_reply(request, call(&own)))?;
            return Ok(None);
        }
        Err(error) => return Ok(Some(page_reply(request, Err(error)))),
    }
    let done = page_request(shared, connection, page.action.as_deref(), &page.args);
    Ok(Some(page_reply(request, done)))
}

pub(in super::super) fn page_reply(request: String, done: Result<Option<Value>>) -> Value {
    let mut reply = wire::PageResult {
        request,
        ok: true,
        data: None,
        reason: None,
        message: None,
    };
    match done {
        Ok(data) => reply.data = data,
        Err(error) => {
            let (reason, message) = explain(&error);
            reply.ok = false;
            reply.reason = reason;
            reply.message = Some(message);
        }
    }
    wire::tagged("page_result", &reply)
}

pub(super) fn handle_action(
    shared: &Arc<Shared>,
    connection: u64,
    device: &str,
    kind: &str,
    value: &Value,
) -> Result<Option<Value>> {
    let frame: wire::ActionRequest = read_frame(value, "Invalid request")?;
    let request = short_field(frame.request.as_deref(), "Missing request ID")?.to_owned();
    let action = frame.action.clone().unwrap_or_default();
    let args = &frame.args;
    if !super::commands::changes(kind, &action, args) {
        return command_request(
            shared,
            device,
            ActionCall {
                connection,
                recorded: None,
                kind,
                request,
                action,
            },
            args,
        );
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
    let recorded = super::Recorded {
        device: device.to_owned(),
        id: request.clone(),
        lane: super::commands::lane(device, kind, &action, args),
    };
    let answer = command_request(
        shared,
        device,
        ActionCall {
            connection,
            recorded: Some(recorded),
            kind,
            request: request.clone(),
            action,
        },
        args,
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
