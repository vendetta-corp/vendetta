//! Private on-disk media cache for images, documents, and videos sent to agents.

use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::{Duration, SystemTime},
};

use crate::Image;

const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
/// Photos and documents, and an owner's videos beside them (1 GiB).
const MAX_BYTES: u64 = 1152 * 1024 * 1024;
const MAX_FILES: usize = 256;
// Matching the worker's other private-file handling.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const NONBLOCK: i32 = libc::O_NONBLOCK;
const DIRECTORY: i32 = libc::O_DIRECTORY;

/// Private attachments outlive worker restarts, but never enter its checkpoint.
/// File modification times are the only persisted retention metadata.
pub struct Cache {
    path: PathBuf,
    owner: u32,
    max_bytes: u64,
    max_files: usize,
    max_document_bytes: usize,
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
    pub fn new(path: PathBuf) -> Result<Self> {
        Self::with_limits(path, MAX_BYTES, MAX_FILES, crate::MAX_DOCUMENT_BYTES)
    }

    fn with_limits(
        path: PathBuf,
        max_bytes: u64,
        max_files: usize,
        max_document_bytes: usize,
    ) -> Result<Self> {
        let path = if path.is_absolute() {
            path
        } else {
            std::env::current_dir()
                .context("Cannot resolve photo cache directory")?
                .join(path)
        };
        let mut cache = Self {
            path,
            owner: vendetta_protocol_rt::process::uid(),
            max_bytes,
            max_files,
            max_document_bytes,
        };
        cache.cleanup()?;
        Ok(cache)
    }

    pub fn put(&mut self, image: &Image) -> Result<PathBuf> {
        self.put_bytes(image.bytes(), "image-", image.extension())
    }

    pub fn put_document(&mut self, bytes: &[u8], file_name: Option<&str>) -> Result<PathBuf> {
        ensure!(
            bytes.len() <= self.max_document_bytes,
            "Document exceeds size limit"
        );
        self.put_bytes(bytes, "document-", document_extension(file_name))
    }

    /// An owner's uploaded video or document, copied from its kept file
    /// without holding it.
    pub fn put_file(
        &mut self,
        source: &std::path::Path,
        video: bool,
        mime: &str,
        file_name: Option<&str>,
    ) -> Result<PathBuf> {
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW)
            .open(source)
            .context("The file is no longer kept")?;
        let size = input
            .metadata()
            .context("The file is no longer kept")?
            .len();
        ensure!(
            size <= crate::video::MAX_VIDEO_BYTES,
            "File exceeds size limit"
        );
        let (prefix, extension) = if video {
            (
                "video-",
                if mime == "video/quicktime" {
                    "mov"
                } else {
                    "mp4"
                },
            )
        } else {
            ("document-", document_extension(file_name))
        };
        self.put_with(size, prefix, extension, |file| {
            let copied = std::io::copy(&mut input, file).context("Cannot copy the file")?;
            ensure!(copied == size, "The file changed while being copied");
            Ok(())
        })
    }

    fn put_bytes(&mut self, payload: &[u8], prefix: &str, extension: &str) -> Result<PathBuf> {
        self.put_with(payload.len() as u64, prefix, extension, |file| {
            file.write_all(payload).context("Cannot write cached image")
        })
    }

    fn put_with(
        &mut self,
        size: u64,
        prefix: &str,
        extension: &str,
        mut write: impl FnMut(&mut File) -> Result<()>,
    ) -> Result<PathBuf> {
        let directory = self
            .directory(true)?
            .context("Photo cache is unavailable")?;
        let (count, bytes) = self.clean(&directory, SystemTime::now())?;
        ensure!(
            count < self.max_files && size <= self.max_bytes.saturating_sub(bytes),
            "Photo cache is full; attachments stay for 24 hours, or while their message waits"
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
                write(&mut file)?;
                file.sync_all().context("Cannot sync cached image")?;
                let current =
                    fs::symlink_metadata(&anchored).context("Cannot recheck cached image")?;
                validate_file(&current, self.owner)?;
                ensure!(
                    same_file(&created, &current) && current.len() == size,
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

    pub fn cleanup(&mut self) -> Result<()> {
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
            anchored: vendetta_protocol_rt::process::anchored(&file)
                .context("Cannot anchor photo cache directory")?,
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
                index < self.max_files,
                "Photo cache directory has too many entries"
            );
            let entry = entry.context("Cannot inspect photo cache entry")?;
            ensure!(
                entry.file_name().to_str().is_some_and(recognized_name),
                "Photo cache directory contains an unexpected entry"
            );
            let path = directory.anchored.join(entry.file_name());
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                // Its message was cancelled meanwhile.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error).context("Cannot inspect cached image"),
            };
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
            bytes <= self.max_bytes,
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
    } else if let Some(nonce) = stem.strip_prefix("video-") {
        if !matches!(extension, "mp4" | "mov") {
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

pub fn document_extension(file_name: Option<&str>) -> &str {
    file_name
        .and_then(|name| name.rsplit_once('.').map(|(_, extension)| extension))
        .filter(|extension| safe_extension(extension))
        .unwrap_or("bin")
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
mod tests;
