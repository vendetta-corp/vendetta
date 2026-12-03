use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

fn file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn attachment(name: &str, mime: &str, size: u64) -> Attachment {
    Attachment {
        path: PathBuf::from(format!("/x/{name}")),
        name: name.into(),
        mime: mime.into(),
        kind: kind_of(mime, size),
        size,
        temporary: false,
    }
}

#[test]
fn a_paste_of_paths_and_file_uris_names_files_and_anything_else_is_text() {
    let dir = tempfile::tempdir().unwrap();
    let shot = file(dir.path(), "shot.png", PNG);
    let spaced = file(dir.path(), "my notes.pdf", b"%PDF-1.7");
    let video = file(dir.path(), "clip.mp4", b"\0\0\0\x18ftypisom");
    let uri = |path: &Path| format!("file://{}", path.display().to_string().replace(' ', "%20"));
    // One path, and a trailing newline as terminals paste it.
    assert_eq!(
        pasted_paths(&format!("{}\n", shot.display())),
        Some(vec![shot.clone()])
    );
    // A path with a space, whole on its line.
    assert_eq!(
        pasted_paths(&spaced.display().to_string()),
        Some(vec![spaced.clone()])
    );
    // URIs, a line each, as a file manager copies them, and with a host.
    assert_eq!(
        pasted_paths(&format!(
            "{}\r\nfile://localhost{}\n",
            uri(&spaced),
            video.display()
        )),
        Some(vec![spaced.clone(), video.clone()])
    );
    // Several on a line: quoted, and with escaped spaces, as a drop pastes them.
    let line = format!(
        "'{}' {} {}",
        spaced.display(),
        shot.display(),
        spaced.display().to_string().replace(' ', "\\ ")
    );
    assert_eq!(
        pasted_paths(&line),
        Some(vec![spaced.clone(), shot.clone(), spaced.clone()])
    );
    // Text, a missing file, a relative name, a folder, an open quote: text.
    for text in [
        "hello there".to_owned(),
        format!("{} and more", shot.display()),
        format!("{}/missing.png", dir.path().display()),
        "shot.png".to_owned(),
        dir.path().display().to_string(),
        format!("'{}", shot.display()),
        "   ".to_owned(),
    ] {
        assert_eq!(pasted_paths(&text), None, "{text:?}");
    }
}

#[test]
fn a_file_goes_by_its_bytes_then_its_name_within_the_apps_limits() {
    let dir = tempfile::tempdir().unwrap();
    // A PNG named .jpg is a PNG photo; a PDF named .bin is a PDF.
    let photo = Attachment::from_path(&file(dir.path(), "shot.jpg", PNG)).unwrap();
    assert_eq!(
        (photo.kind, photo.mime.as_str()),
        (Kind::Photo, "image/png")
    );
    let pdf = Attachment::from_path(&file(dir.path(), "doc.bin", b"%PDF-1.7 x")).unwrap();
    assert_eq!(
        (pdf.kind, pdf.mime.as_str()),
        (Kind::Document, "application/pdf")
    );
    let mov = Attachment::from_path(&file(dir.path(), "a.mov", b"\0\0\0\x14ftypqt  ")).unwrap();
    assert_eq!(
        (mov.kind, mov.mime.as_str()),
        (Kind::Video, "video/quicktime")
    );
    let archive = Attachment::from_path(&file(dir.path(), "src.tar.gz", b"\x1f\x8b")).unwrap();
    assert_eq!(
        (archive.kind, archive.mime.as_str()),
        (Kind::Document, "application/gzip")
    );
    // A WebM video and a large image go as files.
    assert_eq!(kind_of("video/webm", 10), Kind::Document);
    assert_eq!(kind_of("image/png", MAX_PHOTO + 1), Kind::Document);
    assert_eq!(kind_of("image/gif", 10), Kind::Document);
    assert!(Attachment::from_path(&file(dir.path(), "empty.txt", b"")).is_err());
    assert!(Attachment::from_path(dir.path()).is_err());
}

#[test]
fn videos_and_large_files_upload_and_the_rest_goes_inline() {
    let list = [
        attachment("a.png", "image/png", 3 * MIB),
        attachment("b.pdf", "application/pdf", 2 * MIB),
        attachment("c.mp4", "video/mp4", 100 * MIB),
        attachment("d.zip", "application/zip", 30 * MIB),
        // Inline would pass 32 MiB together: it uploads.
        attachment("e.bin", "application/octet-stream", 19 * MIB),
        attachment("f.bin", "application/octet-stream", 19 * MIB),
    ];
    assert_eq!(
        plan(&list).unwrap(),
        [false, false, true, true, false, true]
    );
    // Five uploads are one too many.
    let five: Vec<_> = (0..5)
        .map(|i| attachment(&format!("{i}.mp4"), "video/mp4", MIB))
        .collect();
    assert!(plan(&five).is_err());
    let photos: Vec<_> = (0..5)
        .map(|i| attachment(&format!("{i}.png"), "image/png", 7 * MIB))
        .collect();
    assert!(plan(&photos).is_err());
    let many: Vec<_> = (0..11)
        .map(|i| attachment(&format!("{i}.txt"), "text/plain", 1))
        .collect();
    assert!(plan(&many).is_err());
}

#[test]
fn a_chip_reads_name_type_and_size() {
    assert_eq!(
        attachment("image.png", "image/png", 240 * 1024).chip(),
        "image.png · PNG · 240 KB"
    );
    assert_eq!(
        attachment("shot.jpg", "image/jpeg", 812).chip(),
        "shot.jpg · JPEG · 812 B"
    );
    assert_eq!(
        attachment("talk.mp4", "video/mp4", 3 * MIB + MIB / 2).chip(),
        "talk.mp4 · MP4 · 3.5 MB"
    );
    assert_eq!(
        attachment("README", "application/octet-stream", 2048).chip(),
        "README · File · 2 KB"
    );
    assert_eq!(
        attachment("data", "application/pdf", 2048).chip(),
        "data · PDF · 2 KB"
    );
}

#[test]
fn tab_completes_as_far_as_the_files_agree() {
    let dir = tempfile::tempdir().unwrap();
    file(dir.path(), "report-2026.pdf", b"x");
    file(dir.path(), "report-2025.pdf", b"x");
    file(dir.path(), ".hidden", b"x");
    std::fs::create_dir(dir.path().join("photos")).unwrap();
    let root = format!("{}/", dir.path().display());
    let (input, names) = complete(&format!("{root}rep"));
    assert_eq!(input, format!("{root}report-202"));
    assert_eq!(names, ["report-2025.pdf", "report-2026.pdf"]);
    let (input, names) = complete(&format!("{root}ph"));
    assert_eq!(
        (input, names),
        (format!("{root}photos/"), vec!["photos/".to_owned()])
    );
    let (_, names) = complete(&root);
    assert_eq!(names, ["photos/", "report-2025.pdf", "report-2026.pdf"]);
    let (input, names) = complete(&format!("{root}nothing"));
    assert_eq!((input, names.len()), (format!("{root}nothing"), 0));
    assert_eq!(
        prompt_path(&format!(" {root}photos ")),
        dir.path().join("photos")
    );
}

#[test]
fn a_clipboard_image_is_kept_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("clip");
    let kept = keep(&folder, PNG).unwrap();
    assert_eq!(
        (kept.name.as_str(), kept.kind, kept.temporary),
        ("image.png", Kind::Photo, true)
    );
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&kept.path)), (0o700, 0o600));
    kept.discard();
    assert!(!kept.path.exists());
}
