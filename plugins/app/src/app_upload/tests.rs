use super::*;
use std::path::Path;

fn tiny_mp4() -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/media/tiny.mp4")).unwrap()
}

fn start(upload: &str, kind: wire::UploadKind, mime: &str, size: usize) -> wire::UploadStart {
    wire::UploadStart {
        upload: upload.into(),
        kind,
        mime: mime.into(),
        size: size as u32,
        file_name: Some("clip.mp4".into()),
    }
}

fn uploads() -> (tempfile::TempDir, Uploads) {
    let directory = tempfile::tempdir().unwrap();
    let uploads = Uploads::open(directory.path().join("uploads")).unwrap();
    (directory, uploads)
}

#[test]
fn a_video_arrives_in_pieces_resumes_at_what_is_held_and_is_checked_once_whole() {
    let (_directory, mut uploads) = uploads();
    let video = tiny_mp4();
    let half = video.len() / 2;
    let status = uploads
        .start(
            "d",
            start("u1", wire::UploadKind::Video, "video/mp4", video.len()),
        )
        .unwrap();
    assert_eq!(
        (status.received, status.chunk, status.complete),
        (0, CHUNK, false)
    );
    let status = uploads.chunk("d", 0, "u1", &video[..half]).unwrap();
    assert_eq!(status.received as usize, half);
    // A repeated or skipped piece adds nothing; the client continues from `received`.
    assert_eq!(
        uploads
            .chunk("d", 0, "u1", &video[..half])
            .unwrap()
            .received as usize,
        half
    );
    assert_eq!(
        uploads
            .chunk("d", 1, "u1", &video[half..])
            .unwrap()
            .received as usize,
        half
    );
    // A reconnect resumes the same file, and another device's ID is its own.
    let resumed = uploads
        .start(
            "d",
            start("u1", wire::UploadKind::Video, "video/mp4", video.len()),
        )
        .unwrap();
    assert_eq!(resumed.received as usize, half);
    assert!(uploads.checked("other", "u1").is_err());
    assert!(
        uploads.checked("d", "u1").is_err(),
        "not complete until every byte arrived"
    );
    let done = uploads
        .chunk("d", half as u32, "u1", &video[half..])
        .unwrap();
    assert!(done.complete);
    let checked = uploads.checked("d", "u1").unwrap();
    assert!(checked.video);
    assert_eq!(checked.meta.mime, "video/mp4");
    assert!(checked.meta.owner && checked.meta.duration_ms.is_some());
    assert_eq!(fs::read(&checked.path).unwrap(), video);
    // It stays for a send again until cancelled.
    assert!(uploads.checked("d", "u1").is_ok());
    uploads.cancel("d", "u1");
    assert!(uploads.checked("d", "u1").is_err());
    assert!(!checked.path.exists());
}

#[test]
fn what_is_not_a_playable_video_is_refused_and_removed() {
    let (_directory, mut uploads) = uploads();
    let bytes = vec![7u8; 1000];
    uploads
        .start(
            "d",
            start("u", wire::UploadKind::Video, "video/mp4", bytes.len()),
        )
        .unwrap();
    let error = uploads.chunk("d", 0, "u", &bytes).unwrap_err();
    assert!(format!("{error:#}").contains("H.264 or HEVC"), "{error:#}");
    assert!(
        uploads.chunk("d", 0, "u", &bytes).is_err(),
        "no longer held"
    );
    assert!(
        uploads
            .start("d", start("w", wire::UploadKind::Video, "video/webm", 10))
            .is_err()
    );
    assert!(
        uploads
            .start(
                "d",
                start("w", wire::UploadKind::Video, "video/mp4", 257 * 1024 * 1024)
            )
            .is_err()
    );
    // A piece past the declared size removes it.
    uploads
        .start("d", start("x", wire::UploadKind::Document, "text/plain", 4))
        .unwrap();
    assert!(uploads.chunk("d", 0, "x", b"too long").is_err());
    assert!(uploads.checked("d", "x").is_err());
}

#[test]
fn a_document_of_any_type_is_hashed_and_kept_without_a_video_check() {
    let (_directory, mut uploads) = uploads();
    let bytes = vec![1u8; 3 * 1024 * 1024];
    uploads
        .start(
            "d",
            start(
                "doc",
                wire::UploadKind::Document,
                "application/zip",
                bytes.len(),
            ),
        )
        .unwrap();
    uploads
        .chunk("d", 0, "doc", &bytes[..CHUNK as usize])
        .unwrap();
    let done = uploads
        .chunk("d", CHUNK, "doc", &bytes[CHUNK as usize..])
        .unwrap();
    assert!(done.complete);
    let checked = uploads.checked("d", "doc").unwrap();
    assert!(!checked.video);
    assert_eq!(checked.meta.mime, "application/zip");
    assert_eq!(checked.meta.size, bytes.len() as u64);
    // The same ID as another kind starts over.
    let again = uploads
        .start(
            "d",
            start("doc", wire::UploadKind::Video, "video/mp4", bytes.len()),
        )
        .unwrap();
    assert_eq!((again.received, again.complete), (0, false));
}

#[test]
fn a_device_holds_two_messages_and_another_removes_its_least_recently_used() {
    let (_directory, mut uploads) = uploads();
    let ids: Vec<String> = (0..MAX_PER_DEVICE).map(|i| format!("u{i}")).collect();
    for id in &ids {
        uploads
            .start(
                "dev",
                start(id, wire::UploadKind::Document, "text/plain", 1),
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    // Touching the first makes the second the least recently used.
    uploads.chunk("dev", 0, "u0", b"x").unwrap();
    uploads
        .start(
            "dev",
            start("new", wire::UploadKind::Document, "text/plain", 1),
        )
        .unwrap();
    assert!(uploads.chunk("dev", 0, "u1", b"x").is_err());
    for id in ids.iter().skip(2).map(String::as_str).chain(["new"]) {
        assert!(uploads.chunk("dev", 0, id, b"x").unwrap().complete);
    }
    assert!(uploads.checked("dev", "u0").is_ok());
}

#[test]
fn room_in_all_never_takes_the_message_a_device_uploads_now() {
    let (_directory, mut uploads) = uploads();
    let size = MAX_UPLOAD as usize;
    let begin = |uploads: &mut Uploads, device: &str, id: &str| {
        uploads.start(
            device,
            start(id, wire::UploadKind::Document, "text/plain", size),
        )
    };
    for id in ["a", "b", "c", "d", "e", "f", "g"] {
        begin(&mut uploads, "dev", id).unwrap();
    }
    begin(&mut uploads, "other", "x").unwrap();
    // All idle a minute: another device's goes for room, the device's own stay.
    for entry in uploads.entries.values_mut() {
        entry.touched -= Duration::from_secs(120);
    }
    begin(&mut uploads, "dev", "h").unwrap();
    assert!(uploads.chunk("other", 0, "x", b"x").is_err());
    let error = begin(&mut uploads, "dev", "i").err().unwrap();
    assert!(error.to_string().contains("try again"), "{error}");
    for id in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        assert_eq!(uploads.chunk("dev", 1, id, b"x").unwrap().received, 0);
    }
}

#[test]
fn nothing_survives_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("uploads");
    let mut uploads = Uploads::open(path.clone()).unwrap();
    uploads
        .start("d", start("u", wire::UploadKind::Document, "text/plain", 2))
        .unwrap();
    uploads.chunk("d", 0, "u", b"h").unwrap();
    let mut uploads = Uploads::open(path.clone()).unwrap();
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    assert!(uploads.chunk("d", 1, "u", b"i").is_err());
}
