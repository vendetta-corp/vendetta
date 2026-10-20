use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
    time::{Duration, SystemTime},
};

use muxscope_media::Image;

const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 256;
// Linux flags, matching the worker's other private-file handling.
const NOFOLLOW: i32 = 0x20000;
const NONBLOCK: i32 = 0x800;
const DIRECTORY: i32 = 0x10000;

/// Private attachments outlive worker restarts, but never enter its checkpoint.
/// File modification times are the only persisted retention metadata.
pub(super) struct Cache {
    path: PathBuf,
    owner: u32,
}

struct Directory {
    file: File,
    // Anchor every scan/write/unlink to the opened directory, not a replaceable path.
    anchored: PathBuf,
}

struct Entry {
    path: PathBuf,
    metadata: Metadata,
    expired: bool,
}

impl Cache {
    pub(super) fn new(path: PathBuf) -> Result<Self> {
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .context("Cannot resolve photo cache directory")?
                .join(path)
        };
        let mut cache = Self {
            path,
            owner: fs::metadata("/proc/self")
                .context("Cannot determine photo cache owner")?
                .uid(),
        };
        cache.cleanup()?;
        Ok(cache)
    }

    pub(super) fn put(&mut self, image: &Image) -> Result<PathBuf> {
        self.put_bytes(image.bytes(), "image-", image.extension())
    }

    pub(super) fn put_document(
        &mut self,
        bytes: &[u8],
        file_name: Option<&str>,
    ) -> Result<PathBuf> {
        ensure!(
            bytes.len() <= super::MAX_DOCUMENT_BYTES,
            "Document exceeds size limit"
        );
        let extension = file_name
            .and_then(|name| name.rsplit_once('.').map(|(_, extension)| extension))
            .filter(|extension| safe_extension(extension))
            .unwrap_or("bin");
        self.put_bytes(bytes, "document-", extension)
    }

    fn put_bytes(&mut self, payload: &[u8], prefix: &str, extension: &str) -> Result<PathBuf> {
        let directory = self
            .directory(true)?
            .context("Photo cache is unavailable")?;
        let (count, bytes) = self.clean(&directory, SystemTime::now())?;
        ensure!(
            count < MAX_FILES && payload.len() as u64 <= MAX_BYTES.saturating_sub(bytes),
            "Photo cache is full; retained attachments cannot be evicted before 24 hours"
        );
        for _ in 0..8 {
            let name = random_name(prefix, extension)?;
            let anchored = directory.anchored.join(&name);
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(NOFOLLOW | NONBLOCK)
                .open(&anchored)
            {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).context("Cannot create private cached image"),
            };
            let created = file
                .metadata()
                .context("Cannot inspect newly cached image")?;
            let result = (|| -> Result<()> {
                validate_file(&created, self.owner)?;
                file.write_all(payload)
                    .context("Cannot write cached image")?;
                file.sync_all().context("Cannot sync cached image")?;
                let current =
                    fs::symlink_metadata(&anchored).context("Cannot recheck cached image")?;
                validate_file(&current, self.owner)?;
                ensure!(
                    same_file(&created, &current) && current.len() == payload.len() as u64,
                    "Cached image changed while being written"
                );
                self.validate_directory(&directory)?;
                directory
                    .file
                    .sync_all()
                    .context("Cannot sync photo cache directory")?;
                Ok(())
            })();
            if let Err(error) = result {
                // Never remove a replacement at this name after a failed write.
                if fs::symlink_metadata(&anchored)
                    .is_ok_and(|current| same_file(&created, &current))
                {
                    let _ = fs::remove_file(&anchored);
                }
                return Err(error);
            }
            return Ok(self.path.join(name));
        }
        bail!("Cannot allocate a unique cached image name")
    }

    pub(super) fn cleanup(&mut self) -> Result<()> {
        if let Some(directory) = self.directory(false)? {
            self.clean(&directory, SystemTime::now())?;
        }
        Ok(())
    }

    fn directory(&self, create: bool) -> Result<Option<Directory>> {
        let open = || {
            OpenOptions::new()
                .read(true)
                .custom_flags(NOFOLLOW | NONBLOCK | DIRECTORY)
                .open(&self.path)
        };
        let file = match open() {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !create {
                    // A dangling symlink is not an absent cache directory.
                    match fs::symlink_metadata(&self.path) {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            return Ok(None);
                        }
                        _ => bail!("Photo cache directory is not safe"),
                    }
                }
                match fs::DirBuilder::new().mode(0o700).create(&self.path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error).context("Cannot create photo cache directory"),
                }
                open().context("Cannot safely open photo cache directory")?
            }
            Err(error) => return Err(error).context("Cannot safely open photo cache directory"),
        };
        let directory = Directory {
            anchored: PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())),
            file,
        };
        self.validate_directory(&directory)?;
        Ok(Some(directory))
    }

    fn validate_directory(&self, directory: &Directory) -> Result<()> {
        let metadata = directory
            .file
            .metadata()
            .context("Cannot inspect photo cache directory")?;
        let named =
            fs::symlink_metadata(&self.path).context("Cannot recheck photo cache directory")?;
        ensure!(
            metadata.is_dir()
                && metadata.uid() == self.owner
                && metadata.mode() & 0o7777 == 0o700
                && named.is_dir()
                && same_file(&metadata, &named),
            "Photo cache directory must be owned, mode 0700, and not a symlink"
        );
        Ok(())
    }

    fn clean(&self, directory: &Directory, now: SystemTime) -> Result<(usize, u64)> {
        let mut entries = Vec::new();
        let mut count = 0;
        let mut bytes = 0u64;
        // Validate the complete bounded snapshot before removing anything. Unexpected
        // names are never assumed to be ours, even in this dedicated directory.
        for (index, entry) in fs::read_dir(&directory.anchored)
            .context("Cannot scan photo cache directory")?
            .enumerate()
        {
            ensure!(
                index < MAX_FILES,
                "Photo cache directory has too many entries"
            );
            let entry = entry.context("Cannot inspect photo cache entry")?;
            ensure!(
                entry.file_name().to_str().is_some_and(recognized_name),
                "Photo cache directory contains an unexpected entry"
            );
            let path = directory.anchored.join(entry.file_name());
            let metadata = fs::symlink_metadata(&path).context("Cannot inspect cached image")?;
            validate_file(&metadata, self.owner)?;
            let expired = now
                .duration_since(
                    metadata
                        .modified()
                        .context("Cannot read cached image age")?,
                )
                .is_ok_and(|age| age >= RETENTION);
            if !expired {
                count += 1;
                bytes = bytes
                    .checked_add(metadata.len())
                    .context("Photo cache size overflow")?;
            }
            entries.push(Entry {
                path,
                metadata,
                expired,
            });
        }
        ensure!(
            bytes <= MAX_BYTES,
            "Photo cache exceeds its retained payload limit"
        );
        self.validate_directory(directory)?;
        let mut removed = false;
        for entry in entries.into_iter().filter(|entry| entry.expired) {
            let current =
                fs::symlink_metadata(&entry.path).context("Cannot recheck expired image")?;
            validate_file(&current, self.owner)?;
            ensure!(
                same_file(&entry.metadata, &current)
                    && entry.metadata.len() == current.len()
                    && entry.metadata.mtime() == current.mtime()
                    && entry.metadata.mtime_nsec() == current.mtime_nsec()
                    && entry.metadata.ctime() == current.ctime()
                    && entry.metadata.ctime_nsec() == current.ctime_nsec(),
                "Cached image changed during cleanup"
            );
            fs::remove_file(&entry.path).context("Cannot remove expired cached image")?;
            removed = true;
        }
        if removed {
            directory
                .file
                .sync_all()
                .context("Cannot sync photo cache cleanup")?;
        }
        Ok((count, bytes))
    }
}

fn validate_file(metadata: &Metadata, owner: u32) -> Result<()> {
    ensure!(
        metadata.is_file()
            && metadata.uid() == owner
            && metadata.mode() & 0o7777 == 0o600
            && metadata.nlink() == 1,
        "Cached images must be owned, mode 0600 regular files with one hard link"
    );
    Ok(())
}

fn same_file(left: &Metadata, right: &Metadata) -> bool {
    left.dev() == right.dev() && left.ino() == right.ino()
}

fn recognized_name(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    let nonce = if let Some(nonce) = stem.strip_prefix("image-") {
        if !matches!(extension, "jpg" | "png" | "webp") {
            return false;
        }
        nonce
    } else if let Some(nonce) = stem.strip_prefix("document-") {
        if !safe_extension(extension) {
            return false;
        }
        nonce
    } else {
        return false;
    };
    nonce.len() == 32
        && nonce
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn safe_extension(extension: &str) -> bool {
    !extension.is_empty()
        && extension.len() <= 16
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn random_name(prefix: &str, extension: &str) -> Result<String> {
    let mut nonce = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut nonce))
        .context("Cannot generate cached image name")?;
    let mut name = String::with_capacity(prefix.len() + 33 + extension.len());
    name.push_str(prefix);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in nonce {
        name.push(HEX[(byte >> 4) as usize] as char);
        name.push(HEX[(byte & 15) as usize] as char);
    }
    name.push('.');
    name.push_str(extension);
    Ok(name)
}

#[cfg(test)]
mod tests {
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
        assert_eq!(metadata.uid(), fs::metadata("/proc/self").unwrap().uid());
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
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x02, 0x00, 0x03, 0x01, 0x01, 0x11,
            0x00, 0xff, 0xd9,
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
            owner: fs::metadata("/proc/self").unwrap().uid(),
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
}
