//! Attachments: remembered references to verified CDN files, native gallery receipts, and bounded downloads without credentials.

use super::payload::component_nodes;
use super::*;

impl Discord {
    pub(super) fn remember_file(
        &mut self,
        attachment: &Value,
        channel: &str,
        voice: bool,
    ) -> Option<(String, String, u64, Option<u32>)> {
        let attachment_id = attachment["id"].as_str().filter(|id| snowflake(id))?;
        let url = attachment["url"]
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, attachment_id))?;
        let mime = attachment["content_type"]
            .as_str()?
            .split(';')
            .next()?
            .trim();
        let limit = if voice {
            MAX_VOICE_REFERENCE
        } else {
            MAX_IMAGE_BYTES
        };
        let size = attachment["size"]
            .as_u64()
            .filter(|size| *size > 0 && *size <= limit as u64)?;
        let duration = if voice {
            if !audio_mime(mime) {
                return None;
            }
            // Any length: past the voice limit only its start is transcribed.
            let duration = attachment["duration_secs"].as_f64().filter(|duration| {
                duration.is_finite() && *duration > 0.0 && *duration <= f64::from(u32::MAX)
            })?;
            Some(duration.ceil() as u32)
        } else {
            if !image_mime(mime) || attachment.get("duration_secs").is_some() {
                return None;
            }
            None
        };
        let (id, unique_id) = self.remember_reference(FileReference {
            url: url.to_owned(),
            unique_id: format!("{channel}:{attachment_id}"),
            size: Some(size),
            mime: Some(mime.to_owned()),
            duration,
            expires: Instant::now()
                + if voice {
                    VOICE_LIFETIME
                } else {
                    MEMORY_LIFETIME
                },
        })?;
        Some((id, unique_id, size, duration))
    }

    pub(super) fn remember_reference(
        &mut self,
        reference: FileReference,
    ) -> Option<(String, String)> {
        if self.files.len() >= MAX_FILES {
            return None;
        }
        self.next_file = self.next_file.checked_add(1)?;
        let id = format!("d{:016x}:{}", self.nonce, self.next_file);
        let unique_id = reference.unique_id.clone();
        self.files.insert(id.clone(), reference);
        Some((id, unique_id))
    }

    pub(super) fn download_file(
        &mut self,
        id: &str,
        unique_id: &str,
        size: Option<u64>,
        duration: Option<u32>,
    ) -> Result<(Vec<u8>, String)> {
        self.expire_memory();
        check_stop(&self.stop)?;
        let file = self
            .files
            .get(id)
            .ok_or_else(|| anyhow!("Discord attachment reference expired or is unavailable"))?;
        ensure!(
            file.unique_id == unique_id && size == file.size && duration == file.duration,
            "Discord attachment reference does not match verified metadata"
        );
        let limit = if duration.is_some() {
            MAX_AUDIO_BYTES
        } else {
            MAX_IMAGE_BYTES
        };
        #[cfg(test)]
        let url = if let Some(endpoint) = &self.endpoint {
            format!("{endpoint}/cdn/{}", unique_id.replace(':', "/"))
        } else {
            file.url.clone()
        };
        #[cfg(not(test))]
        let url = &file.url;
        // The CDN request deliberately has no Authorization header and cannot redirect.
        let request = self
            .agent
            .get(url.as_str())
            .config()
            .timeout_global(Some(self.timeout()));
        #[cfg(test)]
        let request = if self.endpoint.is_some() {
            request.https_only(false).proxy(None)
        } else {
            request
        };
        let mut response = request
            .build()
            .call()
            .map_err(|_| anyhow!("Discord attachment download transport failure"))?;
        ensure!(
            response.status().as_u16() == 200,
            "Discord attachment download HTTP failure"
        );
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .and_then(|mime| mime.split(';').next())
            .map(str::trim)
            .filter(|mime| {
                if duration.is_some() {
                    audio_mime(mime)
                } else {
                    image_mime(mime)
                }
            })
            .ok_or_else(|| anyhow!("Discord attachment content type is missing or unsupported"))?;
        ensure!(
            file.mime.as_deref().is_none_or(|expected| mime == expected),
            "Discord attachment content type does not match verified metadata"
        );
        let length = response
            .headers()
            .get("content-length")
            .map(|value| {
                value
                    .to_str()
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|length| {
                        *length > 0
                            && *length <= limit as u64
                            && file.size.is_none_or(|size| *length == size)
                    })
                    .ok_or_else(|| {
                        anyhow!("Discord attachment download size does not match verified metadata")
                    })
            })
            .transpose()?;
        let mime = mime.to_owned();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit as u64 + 1)
            .read_to_vec()
            .map_err(|_| anyhow!("Discord attachment download invalid or oversized response"))?;
        check_stop(&self.stop)?;
        ensure!(
            !bytes.is_empty()
                && bytes.len() <= limit
                && file.size.is_none_or(|size| bytes.len() as u64 == size)
                && length.is_none_or(|size| bytes.len() as u64 == size),
            "Discord attachment download size does not match verified metadata"
        );
        Ok((bytes, mime))
    }
}

fn image_mime(value: &str) -> bool {
    matches!(value, "image/jpeg" | "image/png" | "image/webp")
}

fn audio_mime(value: &str) -> bool {
    matches!(
        value,
        "audio/ogg"
            | "audio/opus"
            | "audio/mpeg"
            | "audio/mp4"
            | "audio/x-m4a"
            | "audio/wav"
            | "audio/x-wav"
    )
}

pub(super) fn valid_cdn_url(value: &str, channel: &str, attachment: &str) -> bool {
    if value.len() > 4096
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || value.contains(['#', '@', '\\'])
    {
        return false;
    }
    let Ok(uri) = value.parse::<ureq::http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && uri.port_u16().is_none()
        && matches!(
            uri.host(),
            Some("cdn.discordapp.com" | "media.discordapp.net")
        )
        && uri
            .path()
            .strip_prefix(&format!("/attachments/{channel}/{attachment}/"))
            .is_some_and(|filename| !filename.is_empty() && !filename.contains('/'))
}

pub(super) struct GalleryAttachment<'a> {
    pub(super) id: &'a str,
    pub(super) url: &'a str,
    pub(super) filename: Option<&'a str>,
    pub(super) mime: Option<&'a str>,
    pub(super) size: Option<u64>,
}

pub(super) fn gallery_attachment<'a>(
    message: &'a Value,
    channel: &str,
) -> Result<Option<GalleryAttachment<'a>>> {
    let nodes = component_nodes(message)
        .ok_or_else(|| anyhow!("Discord image components exceed bounds"))?;
    ensure!(
        !nodes
            .iter()
            .any(|node| matches!(node["type"].as_u64(), Some(11 | 13))),
        "Discord image message contains unsupported media"
    );
    let mut galleries = nodes.iter().filter(|node| node["type"] == 12);
    let Some(gallery) = galleries.next() else {
        return Ok(None);
    };
    let items = gallery["items"]
        .as_array()
        .filter(|items| items.len() == 1 && galleries.next().is_none())
        .ok_or_else(|| anyhow!("Discord image message must contain exactly one gallery image"))?;
    let attachments = message["attachments"]
        .as_array()
        .filter(|attachments| attachments.len() <= 1)
        .ok_or_else(|| anyhow!("Discord image attachment metadata is invalid"))?;
    let attachment = attachments.first();
    let media = &items[0]["media"];
    let id = media
        .get("attachment_id")
        .or_else(|| attachment.and_then(|attachment| attachment.get("id")))
        .and_then(Value::as_str)
        .filter(|id| snowflake(id))
        .ok_or_else(|| anyhow!("Discord gallery attachment identity is missing"))?;
    let mut url = media["url"]
        .as_str()
        .ok_or_else(|| anyhow!("Discord gallery attachment URL is missing"))?;
    let upload_name = url
        .strip_prefix("attachment://")
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\', '\0']));
    ensure!(
        upload_name.is_some() || valid_cdn_url(url, channel, id),
        "Discord gallery attachment URL does not match its identity"
    );
    let parse_mime = |value: &'a Value| -> Result<&'a str> {
        value
            .as_str()
            .and_then(|mime| mime.split(';').next())
            .map(str::trim)
            .filter(|mime| image_mime(mime))
            .ok_or_else(|| anyhow!("Discord gallery content type is invalid"))
    };
    let mut mime = media.get("content_type").map(parse_mime).transpose()?;
    let mut filename = None;
    let mut size = None;
    if let Some(attachment) = attachment {
        ensure!(
            attachment["id"] == id && attachment.get("duration_secs").is_none(),
            "Discord gallery has unrelated attachment metadata"
        );
        let name = attachment["filename"]
            .as_str()
            .filter(|name| !name.is_empty() && !name.contains(['/', '\\', '\0']))
            .ok_or_else(|| anyhow!("Discord gallery attachment filename is invalid"))?;
        let resolved = attachment["url"]
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, id))
            .ok_or_else(|| anyhow!("Discord gallery attachment URL is invalid"))?;
        ensure!(
            upload_name.is_none_or(|upload| upload == name),
            "Discord gallery upload does not match its attachment"
        );
        let root_mime = parse_mime(&attachment["content_type"])?;
        ensure!(
            mime.is_none_or(|mime| mime == root_mime),
            "Discord gallery content types disagree"
        );
        size = Some(
            attachment["size"]
                .as_u64()
                .filter(|size| *size > 0 && *size <= MAX_IMAGE_BYTES as u64)
                .ok_or_else(|| anyhow!("Discord gallery attachment size is invalid"))?,
        );
        mime = Some(root_mime);
        filename = Some(name);
        if upload_name.is_some() {
            url = resolved;
        }
    } else if upload_name.is_some()
        && let Some(resolved) = media.get("proxy_url")
    {
        url = resolved
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, id))
            .ok_or_else(|| anyhow!("Discord gallery proxy URL does not match its identity"))?;
    }
    Ok(Some(GalleryAttachment {
        id,
        url,
        filename,
        mime,
        size,
    }))
}
