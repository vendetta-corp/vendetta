//! The owner's photos, documents and videos for an agent on another machine (another
//! worker's, or any from the coordinator's app): sent in pieces to its
//! worker (`stage_agent_file`), which writes them where the agent reads
//! them; the prompt then names that worker's path. Nothing is written here.

use super::{Agent, Router};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use std::{
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use vendetta_protocol::rpc::people::MAX_STAGED_PIECE;

impl Router {
    /// `image` as a file where `agent` reads it: here, or on its worker.
    pub(super) fn photo_file(
        &mut self,
        agent: &Agent,
        image: &vendetta_media::Image,
    ) -> Result<PathBuf> {
        if !self.files_unreachable(agent) {
            return self.media.put(image);
        }
        let mut bytes = image.bytes();
        let size = bytes.len() as u64;
        self.stage_file(agent, &mut bytes, size, false, image.extension())
    }

    /// A file the transport keeps, at `source`, written on `agent`'s worker
    /// as [`vendetta_media::photo_cache::Cache::put_file`] writes one here.
    pub(super) fn stage_kept(
        &mut self,
        agent: &Agent,
        source: &Path,
        video: bool,
        mime: &str,
        file_name: Option<&str>,
    ) -> Result<PathBuf> {
        let mut input = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(source)
            .context("The file is no longer kept")?;
        let metadata = input.metadata().context("The file is no longer kept")?;
        ensure!(metadata.is_file(), "The file is no longer kept");
        let size = metadata.len();
        ensure!(
            size <= vendetta_media::video::MAX_VIDEO_BYTES,
            "File exceeds size limit"
        );
        let extension = if !video {
            vendetta_media::photo_cache::document_extension(file_name)
        } else if mime == "video/quicktime" {
            "mov"
        } else {
            "mp4"
        };
        self.stage_file(agent, &mut input, size, video, extension)
    }

    /// `source`, `size` bytes, written on `agent`'s worker as a video
    /// (`mp4` or `mov`) or a document with `extension`: its path there.
    pub(super) fn stage_file(
        &mut self,
        agent: &Agent,
        source: &mut dyn Read,
        size: u64,
        video: bool,
        extension: &str,
    ) -> Result<PathBuf> {
        ensure!(size > 0, "An empty file cannot be sent");
        let mut upload: Option<String> = None;
        let mut offset = 0u64;
        let mut piece = vec![0u8; MAX_STAGED_PIECE];
        loop {
            let want = (size - offset).min(MAX_STAGED_PIECE as u64) as usize;
            source
                .read_exact(&mut piece[..want])
                .context("The file changed while being sent")?;
            self.beat();
            // No effect this router keeps: the file is private until a
            // prompt names it, so nothing is committed first.
            let staged = self.control.call(
                "stage_agent_file",
                json!({"id": agent.id, "upload": upload, "offset": offset, "size": size,
                    "data": STANDARD.encode(&piece[..want]), "video": video,
                    "extension": extension}),
            )?;
            ensure!(staged["id"] == agent.id.as_str(), "Invalid upload response");
            offset += want as u64;
            if offset == size {
                let path = staged["path"].as_str().context("The worker kept no file")?;
                let path = PathBuf::from(path);
                ensure!(path.is_absolute(), "Invalid file path");
                return Ok(path);
            }
            upload = Some(
                staged["upload"]
                    .as_str()
                    .context("Invalid upload response")?
                    .to_owned(),
            );
        }
    }
}
