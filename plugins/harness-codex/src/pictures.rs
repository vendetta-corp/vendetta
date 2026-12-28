//! The pictures of a prompt. Its event names those of the owner's computer by their path, which is
//! never opened: a rollout may be a sandbox's, and a path of its another file here. Codex writes
//! every one whole into the message it sends the model, the record right before.

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use vendetta_harness::{MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES};
use vendetta_protocol::MessageImage;

pub(crate) fn of_prompt(event: &Value, before: &dyn Fn() -> Option<Value>) -> Vec<MessageImage> {
    let payload = &event["payload"];
    let listed = |name: &str| payload[name].as_array().map_or(0, Vec::len);
    let count = match crate::prompt(event) {
        None => 0,
        Some(Value::Array(parts)) => {
            let is_picture =
                |part: &&Value| matches!(part["type"].as_str(), Some("image" | "local_image"));
            parts.iter().filter(is_picture).count()
        }
        Some(_) => listed("images") + listed("local_images"),
    };
    if count == 0 {
        return Vec::new();
    }
    let sent = before().unwrap_or_default();
    let message = &sent["payload"];
    if sent["type"] != "response_item" || message["type"] != "message" || message["role"] != "user"
    {
        return Vec::new();
    }
    let blocks = message["content"].as_array().into_iter().flatten();
    let urls: Vec<_> = blocks
        .filter(|block| block["type"] == "input_image")
        .map(|block| block["image_url"].as_str().unwrap_or_default())
        .collect();
    // Another prompt's, else.
    if urls.len() != count {
        return Vec::new();
    }
    urls.into_iter().filter_map(read).take(MAX_IMAGES).collect()
}

/// The picture of a data URL; none for any other URL, which nobody fetches here.
fn read(url: &str) -> Option<MessageImage> {
    let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    if !matches!(mime, "image/png" | "image/jpeg" | "image/webp")
        || data.len() > MAX_IMAGE_BASE64_BYTES
    {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES).then(|| MessageImage {
        mime_type: mime.to_owned(),
        data: data.to_owned(),
    })
}
