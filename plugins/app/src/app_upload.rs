//! Owner videos and documents uploaded in pieces: a private partial file per device and
//! upload, resumed at the bytes held, checked once whole, and kept until the
//! client cancels it, it sits untouched a day, or bounds evict it. A device
//! holds two messages' worth, so a message's own uploads are never evicted
//! before its send.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    time::{Duration, Instant},
};

use crate::app_wire as wire;
use crate::media_store::Meta;

/// The piece size clients are asked to send.
pub(crate) const CHUNK: u32 = 2 * 1024 * 1024;
/// The largest piece taken.
pub(crate) const MAX_CHUNK: usize = 4 * 1024 * 1024;
/// One upload, a video or a document.
pub(crate) const MAX_UPLOAD: u64 = 256 * 1024 * 1024;
/// Two messages' worth of uploads: the newest message's are never the least
/// recently used.
const MAX_PER_DEVICE: usize = 2 * MAX_PER_MESSAGE;
/// The most attachments a message carries.
const MAX_PER_MESSAGE: usize = 10;
/// Two messages' worth of bytes (`MAX_SEND_UPLOAD_BYTES` each).
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(24 * 60 * 60);

/// A whole upload, checked: what a send keeps.
#[derive(Clone)]
pub(crate) struct Checked {
    pub path: PathBuf,
    pub sha: String,
    pub meta: Meta,
    pub video: bool,
}

struct Entry {
    path: PathBuf,
    video: bool,
    mime: String,
    size: u32,
    file_name: Option<String>,
    received: u32,
    touched: Instant,
    checked: Option<(String, Meta)>,
}

pub(crate) struct Uploads {
    directory: PathBuf,
    entries: HashMap<(String, String), Entry>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.chars().any(char::is_control)
}

impl Uploads {
    /// Uploads under `directory`, emptied: none survive a restart.
    pub(crate) fn open(directory: PathBuf) -> Result<Self> {
        if directory.exists() {
            fs::remove_dir_all(&directory).context("Cannot clear the uploads folder")?;
        }
        vendetta_protocol::private_state_directory(&directory)?;
        Ok(Self {
            directory,
            entries: HashMap::new(),
        })
    }

    fn status(&self, key: &(String, String)) -> wire::UploadStatus {
        let entry = &self.entries[key];
        wire::UploadStatus {
            upload: key.1.clone(),
            received: entry.received,
            size: entry.size,
            chunk: CHUNK,
            complete: entry.checked.is_some(),
            message: None,
        }
    }

    fn remove(&mut self, key: &(String, String)) {
        if let Some(entry) = self.entries.remove(key) {
            let _ = fs::remove_file(entry.path);
        }
    }

    fn expire(&mut self) {
        let stale: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.touched.elapsed() >= IDLE)
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            self.remove(&key);
        }
    }

    /// Starts an upload, or resumes the device's one by that ID when it is
    /// the same file; another file by that ID starts over.
    pub(crate) fn start(
        &mut self,
        device: &str,
        start: wire::UploadStart,
    ) -> Result<wire::UploadStatus> {
        ensure!(valid_id(&start.upload), "Invalid upload ID");
        let video = match start.kind {
            wire::UploadKind::Video => true,
            wire::UploadKind::Document => false,
            _ => bail!("Only videos and documents are uploaded"),
        };
        ensure!(
            !video || matches!(start.mime.as_str(), "video/mp4" | "video/quicktime"),
            "Videos must be MP4 or MOV"
        );
        ensure!(
            !start.mime.is_empty()
                && start.mime.len() <= 128
                && !start.mime.chars().any(char::is_control),
            "Invalid document type"
        );
        ensure!(
            start.size > 0 && u64::from(start.size) <= MAX_UPLOAD,
            "Uploads must be at most 256 MiB"
        );
        let file_name = start
            .file_name
            .filter(|name| name.len() <= 255 && !name.contains(['/', '\0']));
        self.expire();
        let key = (device.to_owned(), start.upload.clone());
        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.size == start.size && entry.mime == start.mime && entry.video == video {
                entry.touched = Instant::now();
                entry.file_name = file_name.or(entry.file_name.take());
                return Ok(self.status(&key));
            }
            self.remove(&key);
        }
        // Room on the device: its least recently used goes.
        let mut mine: Vec<_> = self
            .entries
            .iter()
            .filter(|(other, _)| other.0 == device)
            .map(|(other, entry)| (entry.touched, other.clone()))
            .collect();
        mine.sort();
        while mine.len() >= MAX_PER_DEVICE {
            let (_, oldest) = mine.remove(0);
            self.remove(&oldest);
        }
        // The device's newest, the message it uploads now, stay.
        let current: Vec<_> = mine
            .iter()
            .rev()
            .take(MAX_PER_MESSAGE - 1)
            .map(|(_, key)| key.clone())
            .collect();
        // Room in all: uploads untouched for a minute go, oldest first.
        let mut held: u64 = self.entries.values().map(|e| u64::from(e.size)).sum();
        if held + u64::from(start.size) > MAX_TOTAL {
            let mut idle: Vec<_> = self
                .entries
                .iter()
                .filter(|(other, entry)| {
                    entry.touched.elapsed() >= Duration::from_secs(60) && !current.contains(other)
                })
                .map(|(other, entry)| (entry.touched, other.clone(), entry.size))
                .collect();
            idle.sort();
            for (_, other, size) in idle {
                if held + u64::from(start.size) <= MAX_TOTAL {
                    break;
                }
                self.remove(&other);
                held -= u64::from(size);
            }
            ensure!(
                held + u64::from(start.size) <= MAX_TOTAL,
                "Too many videos are uploading; try again in a minute"
            );
        }
        let suffix: String = crate::random_bytes::<12>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let path = self.directory.join(format!("{suffix}.part"));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .context("Cannot start the upload")?;
        self.entries.insert(
            key.clone(),
            Entry {
                path,
                video,
                mime: start.mime,
                size: start.size,
                file_name,
                received: 0,
                touched: Instant::now(),
                checked: None,
            },
        );
        Ok(self.status(&key))
    }

    /// Adds a piece at the bytes held; a piece elsewhere adds nothing. The
    /// last piece checks the video, and a refused one is removed.
    pub(crate) fn chunk(
        &mut self,
        device: &str,
        offset: u32,
        upload: &str,
        data: &[u8],
    ) -> Result<wire::UploadStatus> {
        let key = (device.to_owned(), upload.to_owned());
        let entry = self
            .entries
            .get_mut(&key)
            .context("That upload is no longer held; start it again")?;
        entry.touched = Instant::now();
        if offset != entry.received || entry.checked.is_some() {
            return Ok(self.status(&key));
        }
        ensure!(data.len() <= MAX_CHUNK, "Upload pieces are at most 4 MiB");
        let end = u64::from(offset) + data.len() as u64;
        if end > u64::from(entry.size) {
            self.remove(&key);
            bail!("The upload is longer than its size");
        }
        let written = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&entry.path)?;
            file.seek(SeekFrom::Start(u64::from(offset)))?;
            file.write_all(data)?;
            if end == u64::from(entry.size) {
                file.sync_all()?;
            }
            Ok(())
        })();
        if let Err(error) = written {
            self.remove(&key);
            return Err(error.context("The upload could not be written"));
        }
        entry.received = end as u32;
        if entry.received == entry.size {
            match crate::media_store::Store::check_upload(
                &entry.path,
                entry.video,
                &entry.mime,
                entry.file_name.clone(),
            ) {
                Ok(checked) => entry.checked = Some(checked),
                Err(error) => {
                    self.remove(&key);
                    return Err(error);
                }
            }
        }
        Ok(self.status(&key))
    }

    pub(crate) fn cancel(&mut self, device: &str, upload: &str) {
        self.remove(&(device.to_owned(), upload.to_owned()));
    }

    /// The device's complete upload, for a send to keep.
    pub(crate) fn checked(&mut self, device: &str, upload: &str) -> Result<Checked> {
        self.expire();
        let entry = self
            .entries
            .get_mut(&(device.to_owned(), upload.to_owned()))
            .context("That video's upload is no longer held; upload it again")?;
        let (sha, meta) = entry
            .checked
            .clone()
            .context("That video has not finished uploading")?;
        entry.touched = Instant::now();
        Ok(Checked {
            video: entry.video,
            path: entry.path.clone(),
            sha,
            meta,
        })
    }
}

#[cfg(test)]
mod tests;
