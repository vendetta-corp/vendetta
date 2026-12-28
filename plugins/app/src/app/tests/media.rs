//! Reply media, marks, and history's copies of them.
use super::*;

#[test]
fn reply_media_is_kept_and_its_history_copy_matches_the_live_messages() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let video = files.path().join("intro.mp4");
    fs::copy(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
        &video,
    )
    .unwrap();
    let plot = files.path().join("plot.png");
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 3, 2);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[7; 6]).unwrap();
    }
    fs::write(&plot, &png).unwrap();
    let text = format!(
        "New intro ![plot]({}) [intro]({})",
        plot.display(),
        video.display()
    );
    let anchor = vendetta_protocol::reference::reply_anchor(&text);
    for part in app.render_final(&text, &anchor).unwrap() {
        app.send(&destination, &part).unwrap();
    }
    app.send_image(
        &destination,
        &vendetta_media::Image::read(&plot).unwrap(),
        None,
    )
    .unwrap();
    let pinned = app
        .pin_media(
            &destination,
            &anchor,
            vendetta_media::video::Linked::Video,
            &video,
        )
        .unwrap();
    assert!(crate::media_store::is_pinned(&pinned.id));
    assert_eq!(
        (pinned.mime.as_str(), pinned.width, pinned.height),
        ("video/mp4", Some(160), Some(90))
    );
    assert!(
        pinned
            .duration_ms
            .is_some_and(|ms| (900..=1100).contains(&ms))
    );
    app.send_media(
        &destination,
        &anchor,
        &crate::Attached {
            blob: pinned.clone(),
            label: String::new(),
            notify: true,
        },
    )
    .unwrap();
    let live: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let [_reply, image, shown] = live.as_slice() else {
        panic!("{live:?}")
    };
    assert_eq!((image.kind, shown.kind), (Kind::Image, Kind::Video));
    assert_eq!(shown.blobs, std::slice::from_ref(&pinned));
    assert_eq!(image.same, [wire::media_key(&anchor, &image.blobs[0].id)]);
    assert_eq!(shown.same, [wire::media_key(&anchor, &pinned.id)]);

    // The agent rewrites its file: the same reply delivered again, and its
    // history copy, show the copy first kept.
    fs::write(&video, b"rewritten").unwrap();
    assert_eq!(
        app.pin_media(
            &destination,
            &anchor,
            vendetta_media::video::Linked::Video,
            &video
        )
        .unwrap(),
        pinned
    );
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    let mut app = App::with_hub(reopened.clone(), Arc::new(AtomicBool::new(false)));
    let entry = crate::HistoryEntry {
        source: None,
        owner: false,
        text: text.clone(),
        ts_ms: 1_700_000_000_000,
        key: 9,
        response: false,
        thinking: false,
        anchor: Some(anchor.clone()),
        origin: None,
        files: vec![plot.clone(), video.clone()],
    };
    app.show_history(&destination, std::slice::from_ref(&entry))
        .unwrap();
    let history: Vec<wire::Message> = reopened
        .lock()
        .messages
        .values()
        .flatten()
        .cloned()
        .collect();
    let [copy] = history.as_slice() else {
        panic!("{history:?}")
    };
    assert_eq!(
        copy.blobs.iter().map(|blob| &blob.id).collect::<Vec<_>>(),
        [&image.blobs[0].id, &pinned.id]
    );
    // Every live message shares a key with the copy, so a client holding
    // them drops it; the copy's blobs are exactly theirs.
    for message in &live {
        assert!(
            message.same.iter().any(|key| copy.same.contains(key)),
            "{message:?}"
        );
    }
    // Images are fetched from the store, across the restart.
    assert_eq!(&*app.blob(&image.blobs[0].id).unwrap(), &png);

    // A reply never delivered live is kept from its file as it is now.
    let other = files.path().join("again.mp4");
    fs::copy(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny-rotated.mov"),
        &other,
    )
    .unwrap();
    let fresh = crate::HistoryEntry {
        text: format!("Again [clip]({})", other.display()),
        key: 10,
        ts_ms: 1_700_000_000_500,
        anchor: Some(vendetta_protocol::reference::reply_anchor("Again")),
        files: vec![other.clone()],
        ..entry
    };
    app.show_history(&destination, &[fresh]).unwrap();
    let state = reopened.lock();
    let added = state.messages.values().flatten().last().unwrap();
    assert_eq!(added.blobs.len(), 1);
    assert_eq!(
        (
            added.blobs[0].mime.as_str(),
            added.blobs[0].width,
            added.blobs[0].height
        ),
        ("video/quicktime", Some(90), Some(160))
    );
}

#[test]
fn marks_name_media_of_the_message_they_reply_to() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic_id = hub.lock().snapshot_json()["topics"][0]["id"]
        .as_str()
        .map(str::to_owned);
    let png = |shade: u8| {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[shade; 4]).unwrap();
        }
        bytes
    };
    for shade in [1, 2] {
        app.send_image(
            &destination,
            &vendetta_media::Image::from_bytes(png(shade)).unwrap(),
            None,
        )
        .unwrap();
    }
    let sent: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let mark = |blob: &str| wire::Mark {
        number: 1,
        blob: blob.into(),
        note: "here".into(),
        at_ms: None,
        start_ms: None,
        end_ms: None,
        rect: Some(wire::MarkRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }),
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let send = |reply_to: &str, blob: &str| {
        hub.submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic_id.clone(),
            text: None,
            reply_to: Some(reply_to.into()),
            progress_item: None,
            page: None,
            attachments: vec![Attachment {
                kind: AttachmentKind::Photo,
                mime: "image/png".into(),
                bytes: png(3),
                file_name: None,
                duration: None,
                marks: vec![1],
                video: None,
            }],
            marks: vec![mark(blob)],
        })
    };
    let (first, second) = (&sent[0], &sent[1]);
    let error = send(&first.id, &second.blobs[0].id).unwrap_err();
    assert!(error.to_string().contains("they reply to"), "{error}");
    // After a restart the reply may be gone; what the chat showed still counts.
    assert!(send("1700000000000999", &second.blobs[0].id).is_ok());
    assert!(send(&format!("{}~0", first.id), &first.blobs[0].id).is_err());
    let id = send(&first.id, &first.blobs[0].id).unwrap();
    let state = hub.lock();
    let message = state.message(&topic_id, &id).unwrap();
    assert_eq!(message.marked, first.blobs);
    assert!(message.blobs.is_empty() && message.kind == Kind::Text);
    let update = state.incoming.back().unwrap();
    assert!(
        update
            .marks
            .as_ref()
            .unwrap()
            .block()
            .starts_with("Vendetta marks: ")
    );
    assert!(update.photo.is_some() && update.reply_photo.is_none());
}

#[test]
fn an_image_the_store_cannot_keep_is_said_not_failed() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let index = directory.path().join("media/index.json");
    fs::remove_file(&index).unwrap();
    fs::create_dir(&index).unwrap();
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[5; 4]).unwrap();
    }
    // A failure before anything shows is known: the reply goes on.
    app.send_image(
        &destination,
        &vendetta_media::Image::from_bytes(bytes).unwrap(),
        None,
    )
    .unwrap();
    let state = hub.lock();
    let shown: Vec<_> = state.messages.values().flatten().collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].kind, Kind::Text);
    assert_eq!(
        shown[0].text,
        "Image from the reply was not attached: Vendetta could not keep a copy."
    );
}

#[test]
fn history_copies_files_within_a_budget_per_tick_and_skips_refused_ones() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixture = fs::read(
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../fixtures/media/tiny.mp4"),
    )
    .unwrap();
    // A "video" that is not one, the size of a real one.
    let bad = files.path().join("bad.mp4");
    fs::write(&bad, vec![7u8; fixture.len()]).unwrap();
    let mut paths = vec![bad.clone()];
    for shade in 0..5u8 {
        let path = files.path().join(format!("plot-{shade}.png"));
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Grayscale);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[shade; 4]).unwrap();
        }
        fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    let entries: Vec<crate::HistoryEntry> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let text = format!("Reply {index} [file]({})", path.display());
            crate::HistoryEntry {
                source: None,
                owner: false,
                anchor: Some(vendetta_protocol::reference::reply_anchor(&text)),
                text,
                ts_ms: 1_700_000_000_000 + index as i64,
                key: index as u64,
                response: false,
                thinking: false,
                origin: None,
                files: vec![path.clone()],
            }
        })
        .collect();
    crate::Transport::new_tick(&mut app);
    let error = app.show_history(&destination, &entries).unwrap_err();
    assert!(
        error.downcast_ref::<crate::HistoryDeferred>().is_some(),
        "{error}"
    );
    assert!(
        hub.lock().messages.values().flatten().next().is_none(),
        "nothing shows yet"
    );

    // The refused file becomes a real video, unchanged in size and time:
    // it is not copied again.
    let modified = fs::metadata(&bad).unwrap().modified().unwrap();
    fs::write(&bad, &fixture).unwrap();
    fs::File::options()
        .write(true)
        .open(&bad)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    crate::Transport::new_tick(&mut app);
    app.show_history(&destination, &entries).unwrap();
    let state = hub.lock();
    let shown: Vec<&wire::Message> = state.messages.values().flatten().collect();
    assert_eq!(shown.len(), 6);
    assert!(shown[0].blobs.is_empty(), "a refused file was copied again");
    assert!(shown[1..].iter().all(|message| message.blobs.len() == 1));
}

#[test]
fn a_reply_decides_its_videos_once() {
    let (directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/media");
    let first = files.path().join("intro.mp4");
    let second = files.path().join("again.mov");
    let broken = files.path().join("broken.mp4");
    fs::copy(fixtures.join("tiny.mp4"), &first).unwrap();
    fs::copy(fixtures.join("tiny-rotated.mov"), &second).unwrap();
    fs::write(&broken, b"not a video").unwrap();
    let anchor = "0123456789abcdef";
    let kept = app
        .pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &first,
        )
        .unwrap();
    // Together they pass what one reply may keep.
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &second
        )
        .unwrap_err(),
        vendetta_media::video::Refusal::ReplyTooLarge
    );
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &broken
        )
        .unwrap_err(),
        vendetta_media::video::Refusal::NoConverter
    );
    // Between attempts, after a restart: the kept one is removed, the broken
    // one fixed. The reply still renders as it first did.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    reopened.media().remove(&kept.id);
    fs::copy(fixtures.join("tiny.mp4"), &broken).unwrap();
    let mut app = App::with_hub(reopened, Arc::new(AtomicBool::new(false)));
    let again = app
        .pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &first,
        )
        .unwrap();
    assert_eq!((again.id.as_str(), again.size), (kept.id.as_str(), 0));
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &broken
        )
        .unwrap_err(),
        vendetta_media::video::Refusal::NoConverter
    );
    assert_eq!(
        app.pin_media(
            &destination,
            anchor,
            vendetta_media::video::Linked::Video,
            &second
        )
        .unwrap_err(),
        vendetta_media::video::Refusal::ReplyTooLarge
    );
}

/// The video messages and plain notes the conversion thread added, waited for.
fn converted(hub: &Arc<Hub>, count: usize) -> Vec<wire::Message> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let found: Vec<wire::Message> = hub
            .lock()
            .messages
            .values()
            .flatten()
            .filter(|m| m.kind == Kind::Video || m.text.contains("could not be converted"))
            .cloned()
            .collect();
        if found.len() >= count || std::time::Instant::now() > deadline {
            return found;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn a_video_that_cannot_play_is_converted_and_follows_its_reply() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/media");
    // A stand-in ffmpeg: writes the tiny MP4 where it is told to, or fails for "bad".
    let script = files.path().join("ffmpeg");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$*\" in *bad*) exit 1;; esac\nfor last; do :; done\ncp {} \"$last\"\n",
            fixtures.join("tiny.mp4").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    super::super::convert::TEST_CONVERTER.set(Some(Box::leak(script.into_boxed_path())));
    let clip = files.path().join("clip.webm");
    let bad = files.path().join("bad.mkv");
    fs::write(&clip, b"webm bytes").unwrap();
    fs::write(&bad, b"mkv bytes").unwrap();
    let anchor = "0123456789abcdef";
    let video = vendetta_media::video::Linked::Video;
    assert_eq!(
        app.pin_media(&destination, anchor, video, &clip)
            .unwrap_err(),
        vendetta_media::video::Refusal::Converting
    );
    let sent = converted(&hub, 1);
    let [shown] = sent.as_slice() else {
        panic!("{sent:?}")
    };
    assert_eq!(shown.kind, Kind::Video);
    assert_eq!(shown.blobs[0].mime, "video/mp4");
    assert_eq!(shown.blobs[0].file_name.as_deref(), Some("clip.mp4"));
    assert_eq!(shown.same, [wire::media_key(anchor, &shown.blobs[0].id)]);
    // Kept as the reply's: decided again, as a history copy is, it is that copy.
    let mut again = App::with_hub(hub.clone(), Arc::new(AtomicBool::new(false)));
    assert_eq!(
        again
            .pin_media(&destination, anchor, video, &clip)
            .unwrap()
            .id,
        shown.blobs[0].id
    );
    // One that fails is said below, and stays a link.
    assert_eq!(
        app.pin_media(&destination, anchor, video, &bad)
            .unwrap_err(),
        vendetta_media::video::Refusal::Converting
    );
    let sent = converted(&hub, 2);
    assert!(
        sent[1]
            .text
            .starts_with("Video bad.mkv could not be converted: "),
        "{sent:?}"
    );
    assert_eq!(
        again
            .pin_media(&destination, anchor, video, &bad)
            .unwrap_err(),
        vendetta_media::video::Refusal::NotConverted
    );
}

#[test]
fn a_conversion_a_restart_cut_off_is_tried_once_more() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let clip = files.path().join("clip.webm");
    fs::write(&clip, b"webm bytes").unwrap();
    let anchor = "0123456789abcdef";
    let topic = App::topic_key(&destination).unwrap();
    hub.media()
        .record_reply_refusal(
            topic.as_deref(),
            anchor,
            &clip,
            vendetta_media::video::Refusal::Converting,
        )
        .unwrap();
    // No converter now: it is refused, never tried again.
    let reopened = Arc::new(Hub::open(directory.path().to_path_buf()).unwrap());
    super::super::convert::resume(&reopened);
    assert_eq!(
        reopened
            .media()
            .reply_refusal(topic.as_deref(), anchor, &clip),
        Some(vendetta_media::video::Refusal::NotConverted)
    );
    assert!(reopened.media().converting().is_empty());
}

#[test]
fn spoken_text_comes_back_from_history_exactly() {
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    const VIDEO: &str = "m-3f2a9c0d4b1e8f7a6c5d4e3f2a1b0c9d";
    let mark = wire::Mark {
        number: 1,
        blob: VIDEO.into(),
        note: String::new(),
        at_ms: Some(1),
        start_ms: None,
        end_ms: None,
        rect: None,
        track: None,
        cue: None,
        cue_edit: None,
        suggest: None,
        stroke: None,
    };
    let item = crate::marks::Item {
        id: VIDEO.into(),
        media: crate::marks::Media {
            kind: crate::marks::MediaKind::Video,
            width: 2,
            height: 2,
            duration_ms: Some(10),
        },
        name: "a.mp4".into(),
        sent_from: "/owned/a.mp4".into(),
        pinned: format!("kept by Vendetta, not readable in your sandbox ({VIDEO})"),
        tracks: Vec::new(),
    };
    let block = crate::marks::render(
        std::slice::from_ref(&mark),
        &[item],
        &[],
        &crate::marks::Voice {
            message: true,
            notes: Default::default(),
        },
    );
    // What a transcript may hold that typed text would be read differently for.
    let said = [
        "first\n\n\n\nsecond",
        "earlier\n\nCurrent message:\nnow",
        "Sent from the Vendetta page \"Plan\" (/p/plan.html):\nhi",
        "say \"Vendetta marks: \" and\n\nVendetta marks: the owner marked nothing",
        "line  \n  indented",
    ];
    let entries: Vec<crate::HistoryEntry> = said
        .iter()
        .enumerate()
        .map(|(index, said)| crate::HistoryEntry {
            source: None,
            owner: true,
            anchor: None,
            text: format!("{said}\n\n{block}"),
            ts_ms: 1_700_000_000_000 + index as i64,
            key: index as u64,
            response: false,
            thinking: false,
            origin: None,
            files: Vec::new(),
        })
        .collect();
    app.show_history(&destination, &entries).unwrap();
    let state = hub.lock();
    let copies: Vec<&wire::Message> = state.messages.values().flatten().collect();
    assert_eq!(copies.len(), said.len());
    for (copy, said) in copies.iter().zip(said) {
        assert_eq!(copy.text, "");
        assert_eq!(copy.spoken[0].mark, None);
        assert_eq!(copy.spoken[0].transcript.as_deref(), Some(said));
        assert_eq!(copy.marks.len(), 1, "{said}");
    }
}

#[test]
fn reply_audio_is_kept_named_labelled_and_sounds_once() {
    use vendetta_media::video::{Linked, Refusal};
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    let files = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/media");
    let copy = |from: &str, to: &str| {
        let path = files.path().join(to);
        fs::copy(fixtures.join(from), &path).unwrap();
        path
    };
    let wav = copy("tiny.wav", "whoosh-1.wav");
    let mp3 = copy("tiny.mp3", "whoosh-2.mp3");
    let alac = copy("tiny-alac.m4a", "whoosh-3.m4a");
    // An MP4 link without a video track is audio.
    let aac = copy("tiny.m4a", "whoosh-4.mp4");
    let anchor = vendetta_protocol::reference::reply_anchor("samples");
    let soft = app
        .pin_media(&destination, &anchor, Linked::Audio, &wav)
        .unwrap();
    assert!(crate::media_store::is_pinned(&soft.id));
    assert_eq!(
        (
            soft.mime.as_str(),
            soft.width,
            soft.height,
            soft.duration,
            soft.duration_ms,
            soft.file_name.as_deref()
        ),
        (
            "audio/wav",
            None,
            None,
            None,
            Some(250),
            Some("whoosh-1.wav")
        )
    );
    let named = app
        .pin_media(&destination, &anchor, Linked::Audio, &mp3)
        .unwrap();
    assert_eq!(named.mime, "audio/mpeg");
    assert_eq!(
        app.pin_media(&destination, &anchor, Linked::Audio, &alac),
        Err(Refusal::UnsupportedAudio)
    );
    assert_eq!(
        app.pin_media(&destination, &anchor, Linked::Video, &aac)
            .unwrap()
            .mime,
        "audio/mp4"
    );
    let send = |app: &mut App, blob: &wire::BlobRef, label: &str, notify: bool| {
        app.send_media(
            &destination,
            &anchor,
            &crate::Attached {
                blob: blob.clone(),
                label: label.into(),
                notify,
            },
        )
        .unwrap();
    };
    send(&mut app, &soft, "soft", true);
    send(&mut app, &named, "whoosh-2.mp3", false);
    let live: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let [first, second] = live.as_slice() else {
        panic!("{live:?}")
    };
    assert_eq!((first.kind, first.text.as_str()), (Kind::Audio, "soft"));
    // A link's text that only repeats the file's name adds nothing.
    assert_eq!((second.kind, second.text.as_str()), (Kind::Audio, ""));
    assert_eq!(first.same, [wire::media_key(&anchor, &soft.id)]);
    assert_eq!(receiver.try_recv().unwrap().body, "Audio whoosh-1.wav");
    assert!(receiver.try_recv().is_err());
    // Audio streams through media: fetch refuses it.
    assert!(app.blob(&soft.id).is_err());
}

#[test]
fn history_tracks_are_decided_within_the_budget_per_tick() {
    let (_directory, _hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/media");
    let video = files.path().join("intro.mp4");
    fs::copy(fixtures.join("tiny.mp4"), &video).unwrap();
    let mut paths = vec![video.clone()];
    let mut text = format!("Cut [intro]({})", video.display());
    for part in ["aa", "ab", "ac", "ad", "ae", "af"] {
        let path = files.path().join(format!("intro.{part}.srt"));
        fs::copy(fixtures.join("tiny.narration.srt"), &path).unwrap();
        text.push_str(&format!(" [t]({})", path.display()));
        paths.push(path);
    }
    let anchor = vendetta_protocol::reference::reply_anchor(&text);
    let entries = vec![crate::HistoryEntry {
        source: None,
        owner: false,
        anchor: Some(anchor),
        text,
        ts_ms: 1_700_000_000_000,
        key: 1,
        response: false,
        thinking: false,
        origin: None,
        files: paths,
    }];
    // The video and three tracks fill the first tick; the rest wait.
    crate::Transport::new_tick(&mut app);
    let error = app.show_history(&destination, &entries).unwrap_err();
    assert!(
        error.downcast_ref::<crate::HistoryDeferred>().is_some(),
        "{error}"
    );
    assert_eq!(app.tracks.len(), 3);
    crate::Transport::new_tick(&mut app);
    app.show_history(&destination, &entries).unwrap();
    assert_eq!(app.tracks.len(), 6);
}

#[test]
fn a_track_shared_by_two_videos_takes_a_cue_mark_on_each() {
    use vendetta_media::video::Linked;
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let topic_id = hub.lock().snapshot_json()["topics"][0]["id"]
        .as_str()
        .map(str::to_owned);
    let files = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../fixtures/media");
    let video = fs::read(fixtures.join("tiny.mp4")).unwrap();
    // Two different videos, each with the same narration: one kept track.
    let mut shown = Vec::new();
    for (name, extra) in [("intro", &b""[..]), ("cut", &b"\0\0\0\x08free"[..])] {
        let path = files.path().join(format!("{name}.mp4"));
        fs::write(&path, [video.as_slice(), extra].concat()).unwrap();
        let track = files.path().join(format!("{name}.narration.srt"));
        fs::copy(fixtures.join("tiny.narration.srt"), &track).unwrap();
        let anchor = vendetta_protocol::reference::reply_anchor(name);
        let blob = app
            .pin_media(&destination, &anchor, Linked::Video, &path)
            .unwrap();
        let mut attached = vec![crate::Attached {
            blob,
            label: String::new(),
            notify: true,
        }];
        let notes = app.attach_tracks(
            &destination,
            &anchor,
            &[(path.clone(), Some(0))],
            &mut attached,
            &[(track, String::new())],
        );
        assert!(notes.is_empty(), "{notes:?}");
        app.send_media(&destination, &anchor, &attached[0]).unwrap();
        shown.push(attached.remove(0).blob);
    }
    let track = shown[0].subtitles[0].id.clone();
    assert_eq!(shown[1].subtitles[0].id, track, "one copy for both");
    assert_ne!(shown[0].id, shown[1].id);
    let mark = |number: u32, blob: &str| wire::Mark {
        number,
        blob: blob.into(),
        note: "slower".into(),
        at_ms: None,
        start_ms: Some(300),
        end_ms: Some(650),
        rect: None,
        stroke: None,
        track: Some(track.clone()),
        cue: Some(2),
        cue_edit: None,
        suggest: None,
    };
    let reply_to = hub
        .lock()
        .messages
        .values()
        .flatten()
        .next()
        .unwrap()
        .id
        .clone();
    let id = hub
        .submit(OwnerInput {
            page_marks: None,
            preamble: None,
            postscript: None,
            client_id: "c".into(),
            device: None,
            topic: topic_id.clone(),
            text: Some("Both".into()),
            reply_to: Some(reply_to),
            progress_item: None,
            page: None,
            attachments: Vec::new(),
            marks: vec![mark(1, &shown[0].id), mark(2, &shown[1].id)],
        })
        .unwrap();
    let state = hub.lock();
    let message = state.message(&topic_id, &id).unwrap();
    let marked: Vec<(&str, Vec<&str>)> = message
        .marked
        .iter()
        .map(|blob| {
            (
                blob.id.as_str(),
                blob.subtitles
                    .iter()
                    .map(|track| track.id.as_str())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        marked,
        [
            (shown[0].id.as_str(), vec![track.as_str()]),
            (shown[1].id.as_str(), vec![track.as_str()])
        ]
    );
}

#[test]
fn a_reply_file_is_kept_and_shown_as_a_document() {
    use vendetta_media::video::{Linked, Refusal};
    let (_directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let files = tempfile::tempdir().unwrap();
    let pdf = files.path().join("Intro-Meeting-Plan.pdf");
    fs::write(&pdf, b"%PDF-1.7\n5 pages").unwrap();
    let fake = files.path().join("page.pdf");
    fs::write(&fake, b"<html>").unwrap();
    let anchor = vendetta_protocol::reference::reply_anchor("the plan");
    let blob = app
        .pin_media(&destination, &anchor, Linked::File, &pdf)
        .unwrap();
    assert!(crate::media_store::is_pinned(&blob.id));
    assert_eq!(
        (
            blob.mime.as_str(),
            blob.size,
            blob.file_name.as_deref(),
            blob.width
        ),
        ("application/pdf", 16, Some("Intro-Meeting-Plan.pdf"), None)
    );
    assert_eq!(
        app.pin_media(&destination, &anchor, Linked::File, &fake),
        Err(Refusal::UnsupportedFile)
    );
    app.send_media(
        &destination,
        &anchor,
        &crate::Attached {
            blob: blob.clone(),
            label: "Meeting plan".into(),
            notify: true,
        },
    )
    .unwrap();
    let live: Vec<wire::Message> = hub.lock().messages.values().flatten().cloned().collect();
    let [message] = live.as_slice() else {
        panic!("{live:?}")
    };
    assert_eq!(
        (message.kind, message.from, message.text.as_str()),
        (Kind::Document, Sender::Agent, "Meeting plan")
    );
    assert_eq!(message.blobs, std::slice::from_ref(&blob));
    assert_eq!(message.same, [wire::media_key(&anchor, &blob.id)]);
    // Streamed through media, never fetch.
    assert!(app.blob(&blob.id).is_err());
}

#[test]
fn a_voice_note_without_ffmpeg_names_the_host_that_lacks_it() {
    let empty = tempfile::tempdir().unwrap();
    // nextest runs each test in its own process: PATH is this test's alone.
    unsafe { std::env::set_var("PATH", empty.path()) };
    // Stereo: only 16-bit mono WAV is read without ffmpeg.
    let mut wav = vendetta_transcription::wav_file(16_000, &[0; 3200]);
    wav[22] = 2;
    wav[28..32].copy_from_slice(&64_000u32.to_le_bytes());
    wav[32] = 4;
    let refused = crate::app::measure_voice(&wav, &AtomicBool::new(false))
        .unwrap_err()
        .to_string();
    let host = vendetta_protocol_rt::programs::host_name();
    assert_eq!(
        refused,
        format!(
            "ffmpeg is not installed on {host}, so voice recordings cannot be read there. \
             Install it there: install ffmpeg with your package manager"
        )
    );
}

/// Another computer's worker sends its agent's pictures without where they are.
#[test]
fn a_reply_from_another_computer_has_its_pictures_after_a_restart() {
    let (directory, hub, mut app) = hub();
    let destination = topic(&mut app);
    let anchor = vendetta_protocol::reference::reply_anchor("Two plots");
    for part in app.render_final("Two plots", &anchor).unwrap() {
        app.send(&destination, &part).unwrap();
    }
    for width in [2, 3] {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, 1);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&vec![7; width as usize]).unwrap();
        writer.finish().unwrap();
        let image = vendetta_media::Image::from_bytes(bytes).unwrap();
        app.send_image(&destination, &image, None).unwrap();
    }
    drop((app, hub));
    let hub = Hub::open(directory.path().to_path_buf()).unwrap();
    let kept = hub
        .media()
        .reply_files(destination.thread.as_deref(), &anchor);
    let widths: Vec<_> = kept.iter().map(|picture| picture.width).collect();
    assert_eq!(widths, [Some(2), Some(3)]);
}
