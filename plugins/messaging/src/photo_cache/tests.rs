use super::*;
use base64::Engine;
use std::{
    fs::FileTimes,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

fn png() -> Image {
    Image::from_bytes(base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap()).unwrap()
}

fn private_directory(path: &Path) {
    fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}

fn fixture(path: &Path, index: usize, size: u64, modified: SystemTime) -> PathBuf {
    let path = path.join(format!("image-{index:032x}.png"));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    file.set_len(size).unwrap();
    file.set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    path
}

#[test]
fn creates_private_images_and_preserves_them_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let mut cache = Cache::new(path.clone()).unwrap();
    assert!(!path.exists());
    let image = png();
    let stored = cache.put(&image).unwrap();
    let metadata = fs::metadata(&stored).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    assert_eq!(metadata.uid(), muxscope_protocol::process::uid());
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o700);
    assert!(recognized_name(
        stored.file_name().unwrap().to_str().unwrap()
    ));
    drop(cache);
    let mut restarted = Cache::new(path).unwrap();
    restarted.cleanup().unwrap();
    assert_eq!(fs::read(stored).unwrap(), image.bytes());
}

#[test]
fn documents_keep_bytes_private_and_names_generated_across_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let mut cache = Cache::new(path.clone()).unwrap();
    let payload = b"PK\0\xff\noriginal bytes";
    for (name, extension) in [
        (None, "bin"),
        (Some("../../$(touch forbidden)\nreport.PDF"), "PDF"),
        (Some("../../../escape"), "bin"),
        (Some("file.x/y"), "bin"),
        (Some("file.\nsh"), "bin"),
        (Some("file.abcdefghijklmnopq"), "bin"),
    ] {
        let stored = cache.put_document(payload, name).unwrap();
        assert_eq!(stored.parent(), Some(path.as_path()));
        assert_eq!(stored.extension().unwrap(), extension);
        assert!(
            stored
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("document-")
        );
        let metadata = fs::symlink_metadata(&stored).unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o600);
        assert_eq!(metadata.uid(), cache.owner);
        assert_eq!(metadata.nlink(), 1);
        drop(cache);
        cache = Cache::new(path.clone()).unwrap();
        assert_eq!(fs::read(stored).unwrap(), payload);
    }
    let empty = cache.put_document(&[], Some("empty.txt")).unwrap();
    assert_eq!(fs::read(&empty).unwrap(), Vec::<u8>::new());
    File::options()
        .write(true)
        .open(&empty)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - RETENTION))
        .unwrap();
    drop(cache);
    Cache::new(path.clone()).unwrap();
    assert!(!empty.exists());
    assert_eq!(fs::read_dir(path).unwrap().count(), 6);
}

#[test]
fn document_size_and_shared_capacity_fail_without_partial_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let mut cache = Cache::new(path.clone()).unwrap();
    let payload = vec![0x5a; super::super::MAX_DOCUMENT_BYTES];
    let stored = cache.put_document(&payload, Some("boundary.zip")).unwrap();
    assert_eq!(fs::read(&stored).unwrap(), payload);
    assert!(
        cache
            .put_document(&vec![0; payload.len() + 1], None)
            .is_err()
    );
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
    fixture(
        &path,
        0,
        MAX_BYTES - payload.len() as u64,
        SystemTime::now(),
    );
    assert!(cache.put_document(b"x", None).is_err());
    assert!(cache.put(&png()).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
    // Empty files consume the shared file quota even when the byte quota is full.
    for _ in 2..MAX_FILES {
        cache.put_document(&[], None).unwrap();
    }
    assert!(cache.put_document(&[], None).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), MAX_FILES);
    assert_eq!(fs::read(stored).unwrap(), payload);
}

#[test]
fn document_cleanup_refuses_symlinks_modes_and_hardlinks_atomically() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    let mut cache = Cache::new(path.clone()).unwrap();
    let old = cache.put_document(b"expired", None).unwrap();
    File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - RETENTION))
        .unwrap();
    let target = root.path().join("target");
    fs::write(&target, b"do not touch").unwrap();
    let alias = path.join("document-00000000000000000000000000000000.bin");
    symlink(&target, &alias).unwrap();
    assert!(Cache::new(path.clone()).is_err());
    assert!(old.exists());
    assert_eq!(fs::read(&target).unwrap(), b"do not touch");
    fs::remove_file(&alias).unwrap();
    fs::hard_link(&old, &alias).unwrap();
    assert!(cache.put_document(b"new", None).is_err());
    assert!(old.exists() && alias.exists());
    fs::remove_file(alias).unwrap();
    fs::set_permissions(&old, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(cache.cleanup().is_err());
    assert!(old.exists());
    fs::set_permissions(&old, fs::Permissions::from_mode(0o600)).unwrap();
    cache.cleanup().unwrap();
    assert!(!old.exists());
}

#[test]
fn uses_probed_extensions_for_all_supported_formats() {
    let root = tempfile::tempdir().unwrap();
    let mut cache = Cache::new(root.path().join("cache")).unwrap();
    let jpeg = Image::from_bytes(vec![
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x02, 0x00, 0x03, 0x01, 0x01, 0x11, 0x00,
        0xff, 0xd9,
    ])
    .unwrap();
    let webp = Image::from_bytes(
        base64::engine::general_purpose::STANDARD
            .decode("UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==")
            .unwrap(),
    )
    .unwrap();
    for (image, extension) in [(png(), "png"), (jpeg, "jpg"), (webp, "webp")] {
        let path = cache.put(&image).unwrap();
        assert_eq!(path.extension().unwrap(), extension);
        assert_eq!(fs::read(path).unwrap(), image.bytes());
    }
}

#[test]
fn cleanup_expires_only_images_at_least_24_hours_old() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    let now = SystemTime::now();
    let old = fixture(&path, 1, 10, now - RETENTION);
    let young = fixture(&path, 2, 10, now - RETENTION + Duration::from_secs(1));
    let future = fixture(&path, 3, 10, now + RETENTION);
    let cache = Cache {
        path,
        owner: muxscope_protocol::process::uid(),
    };
    let directory = cache.directory(false).unwrap().unwrap();
    assert_eq!(cache.clean(&directory, now).unwrap(), (2, 20));
    assert!(!old.exists());
    assert!(young.exists());
    assert!(future.exists());
}

#[test]
fn capacity_rejects_new_images_without_evicting_young_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    for index in 0..16 {
        fixture(&path, index, MAX_BYTES / 16, SystemTime::now());
    }
    let mut cache = Cache::new(path.clone()).unwrap();
    assert!(cache.put(&png()).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 16);
    for entry in fs::read_dir(path).unwrap() {
        assert_eq!(entry.unwrap().metadata().unwrap().len(), MAX_BYTES / 16);
    }
}

#[test]
fn startup_and_put_reclaim_expired_capacity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    for index in 0..16 {
        fixture(&path, index, MAX_BYTES / 16, SystemTime::now() - RETENTION);
    }
    let mut cache = Cache::new(path.clone()).unwrap();
    assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
    let stored = cache.put(&png()).unwrap();
    File::options()
        .write(true)
        .open(&stored)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - RETENTION))
        .unwrap();
    let replacement = cache.put(&png()).unwrap();
    assert!(!stored.exists());
    assert_eq!(fs::read(replacement).unwrap(), png().bytes());
}

#[test]
fn file_count_limit_and_scan_guard_never_evict_young_images() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    for index in 0..MAX_FILES {
        fixture(&path, index, 1, SystemTime::now());
    }
    let mut cache = Cache::new(path.clone()).unwrap();
    assert!(cache.put(&png()).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), MAX_FILES);
    for entry in fs::read_dir(&path).unwrap() {
        File::options()
            .write(true)
            .open(entry.unwrap().path())
            .unwrap()
            .set_times(FileTimes::new().set_modified(SystemTime::now() - RETENTION))
            .unwrap();
    }
    fixture(&path, MAX_FILES, 1, SystemTime::now());
    assert!(cache.cleanup().is_err());
    assert_eq!(fs::read_dir(path).unwrap().count(), MAX_FILES + 1);
}

#[test]
fn rejects_directory_and_file_symlinks_without_touching_targets() {
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("outside");
    private_directory(&outside);
    let target = fixture(&outside, 1, 7, SystemTime::now() - RETENTION);
    let alias = root.path().join("alias");
    symlink(&outside, &alias).unwrap();
    assert!(Cache::new(alias).is_err());
    let path = root.path().join("cache");
    private_directory(&path);
    symlink(
        &target,
        path.join("image-00000000000000000000000000000001.png"),
    )
    .unwrap();
    assert!(Cache::new(path).is_err());
    assert_eq!(fs::metadata(target).unwrap().len(), 7);
}

#[test]
fn refuses_hardlinks_insecure_modes_and_unrelated_entries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    let target = fixture(&path, 1, 9, SystemTime::now() - RETENTION);
    let outside = root.path().join("outside");
    fs::hard_link(&target, &outside).unwrap();
    assert!(Cache::new(path.clone()).is_err());
    assert!(target.exists());
    assert_eq!(fs::metadata(&outside).unwrap().len(), 9);
    fs::remove_file(outside).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Cache::new(path.clone()).is_err());
    assert!(target.exists());
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    let unrelated = path.join("user-data.txt");
    fs::write(&unrelated, b"keep this").unwrap();
    assert!(Cache::new(path.clone()).is_err());
    assert_eq!(fs::read(unrelated).unwrap(), b"keep this");
    assert!(target.exists());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Cache::new(path).is_err());
}

#[test]
fn refuses_nonregular_recognized_entries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("cache");
    private_directory(&path);
    let nested = path.join("image-00000000000000000000000000000000.png");
    private_directory(&nested);
    assert!(Cache::new(path).is_err());
    assert!(nested.is_dir());
}
