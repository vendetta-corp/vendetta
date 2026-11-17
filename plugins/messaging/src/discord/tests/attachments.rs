//! Attachment references, downloads, and native galleries against a loopback Discord.

use super::*;

#[test]
fn referenced_images_and_owner_voice_remain_exact_and_download_without_credentials() {
    let server = Server::new(|request| match request.path.as_str() {
        "/cdn/300/501" | "/cdn/300/502" => Reply::bytes(png(), "image/png"),
        "/cdn/300/503" => Reply::bytes(wav(), "audio/wav"),
        _ => ordinary_reply(request),
    });
    let mut client = server.connect();
    let mut reference = message("401", "300", "123", "original caption");
    reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
    let mut current = message("402", "300", "42", "current caption");
    current["attachments"] = json!([attachment("502", "image/png", png().len())]);
    server.push(&mut client, dispatch(reply_to(current, reference)));
    let mut reference = message("403", "300", "42", "");
    reference["flags"] = json!(8192);
    let mut audio = attachment("503", "audio/wav", wav().len());
    audio["duration_secs"] = json!(0.5);
    reference["attachments"] = json!([audio]);
    server.push(
        &mut client,
        dispatch(reply_to(
            message("404", "300", "42", "about this"),
            reference.clone(),
        )),
    );
    reference["id"] = json!("405");
    server.push(&mut client, dispatch(reference));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 3);
    let first = &incoming[0];
    assert_eq!(first.text.as_deref(), Some("current caption"));
    let replied = first.reply_photo.as_ref().unwrap();
    assert_eq!(replied.caption.as_deref(), Some("original caption"));
    assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());
    assert_eq!(
        client
            .download(first.photo.as_ref().unwrap())
            .unwrap()
            .bytes(),
        png()
    );
    client
        .download_voice(incoming[1].reply_voice.as_ref().unwrap())
        .unwrap();
    assert!(incoming[2].text.is_none());
    client
        .download_voice(incoming[2].voice.as_ref().unwrap())
        .unwrap();
    assert!(!replied.photo.id.contains("https"));
    assert_eq!(replied.photo.unique_id, "300:501");
    let downloads = server
        .requests()
        .into_iter()
        .filter(|request| request.path.starts_with("/cdn/"))
        .collect::<Vec<_>>();
    assert_eq!(downloads.len(), 4);
    assert!(downloads.iter().all(|request| {
        !request
            .headers
            .to_ascii_lowercase()
            .contains("authorization:")
    }));
}

#[test]
fn invalid_attachments_urls_durations_and_sizes_fail_closed() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let base = attachment("501", "image/png", png().len());
    let bad_urls = [
        "http://cdn.discordapp.com/attachments/300/501/file",
        "https://cdn.discordapp.com.evil.example/attachments/300/501/file",
        "https://cdn.discordapp.com@evil.example/attachments/300/501/file",
        "https://cdn.discordapp.com:443/attachments/300/501/file",
        "https://cdn.discordapp.com/attachments/999/501/file",
        "https://cdn.discordapp.com/attachments/300/999/file",
        "https://cdn.discordapp.com/attachments/300/501/file#fragment",
    ];
    for (index, url) in bad_urls.into_iter().enumerate() {
        let mut file = base.clone();
        file["url"] = json!(url);
        let mut current = message(&(402 + index).to_string(), "300", "42", "not contextless");
        current["attachments"] = json!([file]);
        server.push(&mut client, dispatch(current));
    }
    let mut oversized = base.clone();
    oversized["size"] = json!(MAX_IMAGE_BYTES + 1);
    let mut current = message("450", "300", "42", "not contextless");
    current["attachments"] = json!([oversized]);
    server.push(&mut client, dispatch(current));
    let mut voice = message("451", "300", "42", "");
    voice["flags"] = json!(8192);
    let mut file = attachment("501", "audio/ogg", 100);
    file["duration_secs"] = json!(0);
    voice["attachments"] = json!([file]);
    server.push(&mut client, dispatch(voice));
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .iter()
            .all(|item| !item.authorized)
    );
    assert!(client.files.is_empty());
}

#[test]
fn download_enforces_size_type_redirect_deadline_and_memory_identity() {
    for failure in ["size", "mime", "redirect", "deadline"] {
        let server = Server::new(move |request| {
            if request.path.starts_with("/cdn/") {
                match failure {
                    "size" => Reply::bytes(vec![0; png().len() + 1], "image/png"),
                    "mime" => Reply::bytes(png(), "text/html"),
                    "redirect" => Reply {
                        status: 302,
                        extra_headers: "Location: https://evil.example/private\r\n".into(),
                        ..Reply::bytes(png(), "image/png")
                    },
                    _ => Reply {
                        delay: Duration::from_secs(2),
                        ..Reply::bytes(png(), "image/png")
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let mut current = message("401", "300", "42", "");
        current["attachments"] = json!([attachment("501", "image/png", png().len())]);
        server.push(&mut client, dispatch(current));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        let photo = incoming[0].photo.as_ref().unwrap();
        client.request_timeout = Duration::from_millis(500);
        assert!(client.download(photo).is_err());
        let mut wrong = photo.clone();
        wrong.unique_id = "300:999".into();
        assert!(client.download(&wrong).is_err());
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with("/cdn/"))
                .count(),
            1
        );
    }
}

#[test]
fn signed_attachment_memory_is_released_only_after_router_acknowledges_update() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut current = message("401", "300", "42", "");
    current["attachments"] = json!([attachment("501", "image/png", png().len())]);
    server.push(&mut client, dispatch(current));
    let first = client.poll(Some(17), &[destination()], &history()).unwrap();
    let id = first[0].photo.as_ref().unwrap().id.clone();
    assert_eq!(
        client.poll(Some(17), &[destination()], &history()).unwrap()[0]
            .photo
            .as_ref()
            .unwrap()
            .id,
        id
    );
    assert!(client.files.contains_key(&id));
    let mut saved = history();
    saved[1].message_id = 401;
    assert!(
        client
            .poll(Some(18), &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
    assert!(!client.files.contains_key(&id));
}

#[test]
fn rich_image_context_keeps_caption_and_downloads_native_component_attachments() {
    let server = Server::new(|request| {
        if request.path == "/cdn/300/501" {
            Reply::bytes(png(), "image/png")
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let source = gallery_message();
    server.push(
        &mut client,
        dispatch(reply_to(
            message("402", "300", "42", "Use this image"),
            source.clone(),
        )),
    );
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert!(incoming[0].authorized);
    assert_eq!(incoming[0].text.as_deref(), Some("Use this image"));
    let replied = incoming[0].reply_photo.as_ref().unwrap();
    assert_eq!(replied.caption.as_deref(), Some("Literal *caption*"));
    assert_eq!(replied.photo.unique_id, "300:501");
    assert_eq!(replied.photo.size, None);
    assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());

    let mut proxy = source.clone();
    let media = &mut proxy["components"][1]["items"][0]["media"];
    media["proxy_url"] = media["url"].clone();
    media["url"] = json!("attachment://image.png");
    proxy["components"].as_array_mut().unwrap().remove(0);
    let content = client.content(&proxy, "300", true).unwrap();
    assert!(content.text.is_none());
    assert_eq!(
        client
            .download(content.photo.as_ref().unwrap())
            .unwrap()
            .bytes(),
        png()
    );
    assert!(
        server
            .requests()
            .iter()
            .filter(|request| request.path.starts_with("/cdn/"))
            .all(|request| !request
                .headers
                .to_ascii_lowercase()
                .contains("authorization:"))
    );

    for (index, failure) in [
        "identity",
        "unresolved",
        "multiple",
        "missing-id",
        "mime",
        "unrelated-file",
        "empty-gallery",
    ]
    .iter()
    .enumerate()
    {
        let mut invalid = source.clone();
        let gallery = &mut invalid["components"][1];
        match *failure {
            "identity" => gallery["items"][0]["media"]["attachment_id"] = json!("999"),
            "unresolved" => gallery["items"][0]["media"]["url"] = json!("attachment://image.png"),
            "multiple" => {
                let item = gallery["items"][0].clone();
                gallery["items"].as_array_mut().unwrap().push(item);
            }
            "missing-id" => {
                gallery["items"][0]["media"]
                    .as_object_mut()
                    .unwrap()
                    .remove("attachment_id");
            }
            "mime" => gallery["items"][0]["media"]["content_type"] = json!("text/html"),
            "unrelated-file" => {
                invalid["attachments"] = json!([attachment("502", "image/png", png().len())])
            }
            _ => invalid["components"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type": 12, "items": []})),
        }
        server.push(
            &mut client,
            dispatch(reply_to(
                message(
                    &(403 + index).to_string(),
                    "300",
                    "42",
                    "Must retain the referenced image",
                ),
                invalid,
            )),
        );
    }
    let offset = Some(incoming[0].sequence + 1);
    let mut cursors = history();
    cursors[1].message_id = 402;
    let mut rejected = client.poll(offset, &[destination()], &cursors).unwrap();
    if rejected.is_empty() {
        rejected = client.poll(offset, &[destination()], &cursors).unwrap();
    }
    assert_eq!(rejected.len(), 7);
    assert!(rejected.iter().all(|item| !item.authorized));
}

#[test]
fn native_gallery_download_validates_http_type_bytes_and_unknown_size() {
    for failure in ["type", "bytes", "size"] {
        let server = Server::new(move |request| {
            if request.path == "/cdn/300/501" {
                match failure {
                    "type" => Reply::bytes(png(), "text/html"),
                    "bytes" => Reply::bytes(png(), "image/jpeg"),
                    _ => Reply::bytes(vec![0; MAX_IMAGE_BYTES + 1], "image/png"),
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let content = client.content(&gallery_message(), "300", true).unwrap();
        let photo = content.photo.unwrap();
        assert!(client.download(&photo).is_err(), "{failure}");
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.path.starts_with("/cdn/"))
                .count(),
            1
        );
    }
}

fn wav() -> Vec<u8> {
    let mut bytes = vec![0; 46];
    bytes[..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&38_u32.to_le_bytes());
    bytes[8..16].copy_from_slice(b"WAVEfmt ");
    bytes[16..20].copy_from_slice(&16_u32.to_le_bytes());
    bytes[20..22].copy_from_slice(&1_u16.to_le_bytes());
    bytes[22..24].copy_from_slice(&1_u16.to_le_bytes());
    bytes[24..28].copy_from_slice(&24_000_u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&48_000_u32.to_le_bytes());
    bytes[32..34].copy_from_slice(&2_u16.to_le_bytes());
    bytes[34..36].copy_from_slice(&16_u16.to_le_bytes());
    bytes[36..40].copy_from_slice(b"data");
    bytes[40..44].copy_from_slice(&2_u32.to_le_bytes());
    bytes
}
