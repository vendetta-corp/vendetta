//! Worker service registration and `post` service call handling for Telegram groups.

use super::{
    RPC_TIMEOUT, WorkerClient, find_binding_with_status,
    outbound::{OutboundPayload, read_reply_media_file, send_outbound_payload},
};
use crate::{
    PLUGIN,
    config::Settings,
    resolve::{BindingStatus, ResolvedBindings},
    telegram_io::RecentMessages,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use vendetta_media::Image;
use vendetta_protocol::{CallerKind, MethodDeclaration, ServiceCall, ServiceDeclaration};
use vendetta_protocol_rt::Heartbeat;
use vendetta_telegram_bot::{
    api::{self, BotClient},
    render::render_markdown_default,
};

pub(super) fn service_declaration() -> Vec<ServiceDeclaration> {
    vec![ServiceDeclaration {
        name: PLUGIN.to_owned(),
        methods: vec![MethodDeclaration {
            name: "post".to_owned(),
            callers: vec![CallerKind::Any],
            deadline_ms: Some(30_000),
            max_args: None,
            max_result: None,
            max_calls: None,
            people: None,
            limits: Default::default(),
            remote: Vec::new(),
            fill: false,
            session_key: None,
            session_end: false,
        }],
        events: Vec::new(),
    }]
}

fn deserialize_chat_id<'de, D>(deserializer: D) -> std::result::Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = <Value as serde::Deserialize>::deserialize(deserializer)?;
    match val {
        Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("chat must be an integer chat_id")),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom("chat must be an integer chat_id")),
        _ => Err(serde::de::Error::custom("chat must be an integer chat_id")),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PostArgs {
    #[serde(deserialize_with = "deserialize_chat_id")]
    chat: i64,
    #[serde(default, alias = "thread_id")]
    topic: Option<i64>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    files: Vec<String>,
}

fn build_file_payloads(files: &[String]) -> Result<Vec<OutboundPayload>> {
    use vendetta_media::video::{Linked, MAX_AUDIO, MAX_VIDEOS};

    let mut payloads = Vec::new();
    let mut photo_images = Vec::new();
    let mut doc_images = Vec::new();
    let mut video_count = 0usize;
    let mut audio_count = 0usize;
    let mut file_count = 0usize;
    let mut media_payloads = Vec::new();

    for raw in files {
        let path = Path::new(raw);
        ensure!(
            path.is_absolute(),
            "attached file path must be absolute: {raw}"
        );
        let normalized = vendetta_media::video::normalize_path(path);
        let ext = normalized
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());

        if matches!(
            ext.as_deref(),
            Some("png" | "jpg" | "jpeg" | "webp" | "gif")
        ) {
            ensure!(
                photo_images.len() + doc_images.len() < 10,
                "at most 10 images per post"
            );
            let image = Image::read(&normalized)
                .with_context(|| format!("read image {}", normalized.display()))?;
            let converted = image
                .webp_photo()
                .with_context(|| format!("convert image {}", normalized.display()))?;
            let final_img = converted.unwrap_or(image);
            if final_img.photo_compatible() {
                photo_images.push(final_img);
            } else {
                doc_images.push(final_img);
            }
            continue;
        }

        let kind = match ext.as_deref() {
            Some("mp4" | "mov" | "webm" | "mkv" | "avi") => {
                video_count += 1;
                ensure!(
                    video_count <= MAX_VIDEOS,
                    "at most {MAX_VIDEOS} videos per post"
                );
                Linked::Video
            }
            Some("mp3" | "wav" | "ogg" | "opus" | "m4a" | "flac" | "aac") => {
                audio_count += 1;
                ensure!(
                    audio_count <= MAX_AUDIO,
                    "at most {MAX_AUDIO} audio files per post"
                );
                Linked::Audio
            }
            _ => {
                file_count += 1;
                ensure!(
                    file_count <= vendetta_media::file::MAX_FILES,
                    "at most {} files per post",
                    vendetta_media::file::MAX_FILES
                );
                Linked::File
            }
        };

        let (bytes, mime) = read_reply_media_file(kind, &normalized)
            .map_err(|err| anyhow::anyhow!("read file {}: {err}", normalized.display()))?;
        let name = normalized
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && n.len() <= 255 && !n.chars().any(char::is_control))
            .unwrap_or("attachment")
            .to_owned();
        let payload = match kind {
            Linked::Video => OutboundPayload::Video {
                bytes,
                name,
                mime: mime.to_owned(),
                caption: None,
            },
            Linked::Audio => OutboundPayload::Audio {
                bytes,
                name,
                mime: mime.to_owned(),
                caption: None,
            },
            Linked::File | Linked::Subtitles => OutboundPayload::Document {
                bytes,
                name,
                mime: mime.to_owned(),
                caption: None,
                disable_content_type_detection: false,
            },
        };
        media_payloads.push(payload);
    }

    if photo_images.len() == 1 {
        payloads.push(OutboundPayload::Photo(photo_images.pop().unwrap()));
    } else if photo_images.len() >= 2 {
        payloads.push(OutboundPayload::MediaGroup(photo_images));
    }
    for img in doc_images {
        payloads.push(OutboundPayload::Document {
            name: format!("image.{}", img.extension()),
            mime: img.mime().to_owned(),
            bytes: img.bytes().to_vec(),
            caption: None,
            disable_content_type_detection: true,
        });
    }
    payloads.extend(media_payloads);
    Ok(payloads)
}

fn build_post_payloads(args: &PostArgs) -> Result<Vec<OutboundPayload>> {
    if let Some(topic) = args.topic {
        ensure!(topic > 0, "topic must be a positive integer");
    }
    let text = args.text.as_deref().unwrap_or("");
    let has_text = !text.trim().is_empty();
    ensure!(
        has_text || !args.files.is_empty(),
        "post requires non-empty text or at least one file"
    );

    let mut payloads = Vec::new();
    if has_text {
        let chunks = render_markdown_default(text);
        for chunk in chunks {
            if !chunk.text.trim().is_empty() {
                payloads.push(OutboundPayload::Chunk(chunk));
            }
        }
    }
    if !args.files.is_empty() {
        payloads.extend(build_file_payloads(&args.files)?);
    }
    ensure!(
        !payloads.is_empty(),
        "post produced no sendable text or files"
    );
    Ok(payloads)
}

fn execute_post_service(
    bot: &BotClient,
    tracker: &mut RecentMessages,
    settings: &Settings,
    resolved: &ResolvedBindings,
    taken: &ServiceCall,
    heartbeat: &Heartbeat,
) -> Result<Value> {
    ensure!(
        taken.method == "post",
        "unknown service method {:?}",
        taken.method
    );
    ensure!(
        taken.caller.on_behalf.is_none(),
        "post service is only available to the owner's local worker"
    );
    let args: PostArgs =
        serde_json::from_value(taken.args.clone()).context("invalid arguments for post")?;
    let Some((_, status)) = find_binding_with_status(settings, resolved, args.chat) else {
        anyhow::bail!("chat {} is not a bound Telegram group", args.chat);
    };
    match status {
        BindingStatus::Conflicted(why) => {
            anyhow::bail!("group binding for chat {} is conflicted: {why}", args.chat);
        }
        BindingStatus::Invalid(err) => {
            anyhow::bail!("group binding for chat {} is invalid: {err}", args.chat);
        }
        _ => {}
    }

    let payloads = build_post_payloads(&args)?;
    let total = payloads.len();
    for (sent, payload) in payloads.iter().enumerate() {
        heartbeat.beat();
        if let Err(err) = send_outbound_payload(bot, tracker, args.chat, args.topic, None, payload)
        {
            let what = format!("send post to chat {}", args.chat);
            let refused = err.is::<api::Refused>();
            return Err(err.context(match (sent, refused) {
                (0, _) => what,
                (_, true) => format!("{what}: only {sent} of its {total} messages were sent"),
                _ => format!(
                    "{what}: {sent} of its {total} messages were sent, and the next may have been"
                ),
            }));
        }
    }
    Ok(json!({
        "ok": true,
        "chat": args.chat,
        "topic": args.topic,
        "sent": total,
    }))
}

pub(super) fn handle_service_call(
    feed: &dyn WorkerClient,
    bot: &BotClient,
    tracker: &mut RecentMessages,
    settings: &Settings,
    resolved: &ResolvedBindings,
    call: u64,
    heartbeat: &Heartbeat,
) {
    let Ok(taken) = feed
        .call_timeout("service_take", json!({ "call": call }), RPC_TIMEOUT)
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
    else {
        return;
    };
    let reply = match execute_post_service(bot, tracker, settings, resolved, &taken, heartbeat) {
        Ok(result) => json!({ "call": call, "result": result }),
        Err(err) => {
            eprintln!(
                "vendetta-telegram-group: service {} failed: {err:#}",
                taken.method
            );
            json!({ "call": call, "error": format!("{err:#}") })
        }
    };
    if let Err(err) = feed.call_timeout("service_reply", reply, RPC_TIMEOUT) {
        eprintln!(
            "vendetta-telegram-group: service_reply for {} failed: {err:#}",
            taken.method
        );
    }
}
