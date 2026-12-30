//! The changes of the media index since it was last written whole, one line each: a new picture
//! writes its own line, however many thousand the index names.
use super::*;

/// Below this the changes are not worth writing the index anew.
const LEAST: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) enum Change {
    /// A new copy.
    Kept {
        sha: String,
        meta: Meta,
    },
    /// A kept copy was shown in a chat.
    Shown {
        sha: String,
        topic: String,
        at_ms: i64,
    },
    Export(Export),
    /// The newest export of a reply's `video` carries a track.
    Track {
        topic: String,
        anchor: String,
        video: PathBuf,
        track: Track,
    },
    Sent(Sent),
    Refused(RefusedFile),
    ReplyRefusal(ReplyRefusal),
    AwaitWords {
        message: String,
        shas: Vec<String>,
    },
    HaveWords {
        message: String,
    },
    /// These copies made room, oldest first.
    Removed {
        shas: Vec<String>,
    },
}

impl Change {
    /// The copy it is about, which never makes room for itself.
    pub(super) fn about(&self) -> &str {
        match self {
            Self::Kept { sha, .. } | Self::Shown { sha, .. } => sha,
            Self::Export(export) => &export.sha,
            Self::Track { track, .. } => &track.sha,
            _ => "",
        }
    }
}

/// The file the changes go to. The index names it by number, so changes it already holds are never
/// read again.
pub(super) struct Changes {
    pub(super) file: File,
    pub(super) bytes: u64,
    /// The size of the index they follow.
    whole: u64,
}

pub(super) fn name(number: u64) -> String {
    format!("changes-{number}.jsonl")
}

impl Changes {
    pub(super) fn create(directory: &Path, number: u64) -> Result<Self> {
        let path = directory.join(name(number));
        let _ = fs::remove_file(&path);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .context("Cannot save the media index")?;
        Ok(Self {
            file,
            bytes: 0,
            whole: 0,
        })
    }

    pub(super) fn follow(&mut self, whole: u64) {
        self.whole = whole;
    }

    /// Whether the index is better written whole: so all writes together stay within a few times
    /// what changed.
    pub(super) fn long(&self) -> bool {
        self.bytes > self.whole.max(LEAST)
    }

    pub(super) fn add(&mut self, change: &Change) -> Result<()> {
        let mut line = serde_json::to_vec(change).context("Cannot save the media index")?;
        line.push(b'\n');
        self.file
            .write_all(&line)
            .and_then(|()| self.file.sync_data())
            .context("Cannot save the media index")?;
        self.bytes += line.len() as u64;
        Ok(())
    }

    /// The changes written, up to one a crash cut short.
    pub(super) fn read(directory: &Path, number: u64) -> Result<Vec<Change>> {
        let raw = read_or_none(&directory.join(name(number)))?.unwrap_or_default();
        let lines = raw.split_inclusive(|byte| *byte == b'\n');
        Ok(lines
            .map_while(|line| serde_json::from_slice(line.strip_suffix(b"\n")?).ok())
            .collect())
    }
}
