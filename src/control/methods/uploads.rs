//! Files the owner sends an agent from an app whose disk is not its
//! worker's (the coordinator's app, or one for another worker's agent):
//! written here in pieces (`stage_agent_file`), in a private media folder of
//! the notifications directory, which marks them as the owner's uploads, and
//! kept a day. The prompt that names them goes on its own (`send_message`).

use super::{Control, Method};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use vendetta_protocol::rpc::people::{MAX_STAGED_PIECE, StageAgentFile, StagedAgentFile};

pub(super) const METHODS: &[Method] = &[("stage_agent_file", stage_agent_file)];

/// How long a file is kept.
const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
/// An upload whose next piece does not come within this ends, its file gone.
const STALLED: Duration = Duration::from_secs(10 * 60);
/// The largest file: an app's largest video or document.
const MAX_FILE: u64 = vendetta_media::video::MAX_VIDEO_BYTES;
/// What the folder holds at most, as a messaging plugin's own cache.
const MAX_BYTES: u64 = 1152 * 1024 * 1024;
const MAX_FILES: usize = 256;

struct Upload {
    /// What it is for, an agent's process (pid and start) or a group's member:
    /// each piece may come with another handle, on another connection.
    to: String,
    path: PathBuf,
    file: File,
    size: u64,
    written: u64,
    touched: Instant,
}

vendetta_instance::instance_local! {
    /// Uploads under way, by their token: pieces may come on different
    /// connections, as the coordinator opens a channel per call.
    static UPLOADS: Mutex<HashMap<String, Upload>> = Mutex::new(HashMap::new());
}

vendetta_instance::instance_local! {
    /// The whole files staged for groups' members, by their token: what each
    /// is for, and its path.
    static WHOLE: Mutex<HashMap<String, (String, PathBuf)>> = Mutex::new(HashMap::new());
}

/// One piece of a file, checked as [`stage`] writes it.
struct Piece<'a> {
    upload: Option<&'a str>,
    offset: u64,
    size: u64,
    extension: &'a str,
    video: bool,
}

/// Writes one piece of a file a group sends the member `to`, which may have
/// no agent running yet. Whole, its path is kept here for [`group_file`].
pub(super) fn stage_for_group(
    args: &vendetta_protocol::rpc::groups::GroupFile,
    to: &str,
) -> Result<vendetta_protocol::rpc::groups::GroupFileStaged> {
    let data = STANDARD
        .decode(&args.data)
        .context("A piece that is not base64")?;
    let piece = Piece {
        upload: args.upload.as_deref(),
        offset: args.offset,
        size: args.size,
        extension: &args.extension,
        video: matches!(args.extension.as_str(), "mp4" | "mov"),
    };
    let (upload, path) = stage(&folder(), &piece, to, &data, SystemTime::now())?;
    let whole = path.is_some();
    if let Some(path) = path {
        let mut kept = WHOLE.lock().unwrap();
        kept.retain(|_, (_, path)| path.exists());
        kept.insert(upload.clone(), (to.to_owned(), path));
    }
    Ok(vendetta_protocol::rpc::groups::GroupFileStaged { upload, whole })
}

/// The file `upload` brought the member `to`, while it is here.
pub(super) fn group_file(to: &str, upload: &str) -> Option<PathBuf> {
    let kept = WHOLE.lock().unwrap();
    let (owner, path) = kept.get(upload)?;
    (owner == to && path.is_file()).then(|| path.clone())
}

/// The folder files are written in.
pub(crate) fn folder() -> PathBuf {
    vendetta_protocol::media_folder(
        &vendetta_protocol_rt::notifications_directory().join("worker-files.json"),
    )
}

fn stage_agent_file(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    // The owner and messaging, or another worker over the coordinator's
    // link, which checked its own caller.
    if !control.is_coordinator_link() {
        control.require_owner("stage_agent_file")?;
    }
    let args: StageAgentFile = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    control.still(&args.id)?;
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    let process = format!("{}:{start}", agent.pid);
    let piece = STANDARD
        .decode(&args.data)
        .context("A piece that is not base64")?;
    let (upload, path) = stage(
        &folder(),
        &Piece {
            upload: args.upload.as_deref(),
            offset: args.offset,
            size: args.size,
            extension: &args.extension,
            video: args.video,
        },
        &process,
        &piece,
        SystemTime::now(),
    )?;
    Ok(serde_json::to_value(StagedAgentFile {
        id: args.id,
        upload,
        path,
    })?)
}

/// Writes one piece of a file for `to` in `folder`: its upload's token, and
/// its path once it is whole.
fn stage(
    folder: &Path,
    args: &Piece,
    to: &str,
    piece: &[u8],
    now: SystemTime,
) -> Result<(String, Option<PathBuf>)> {
    ensure!(
        !piece.is_empty() && piece.len() <= MAX_STAGED_PIECE,
        "A piece holds 1 byte to 4 MiB"
    );
    ensure!(
        (1..=MAX_FILE).contains(&args.size),
        "A file is 1 byte to 256 MiB"
    );
    let mut uploads = UPLOADS.lock().unwrap();
    uploads.retain(|_, upload| {
        let live = upload.touched.elapsed() < STALLED;
        if !live {
            let _ = fs::remove_file(&upload.path);
        }
        live
    });
    let token = match args.upload {
        Some(token) => token.to_owned(),
        None => {
            ensure!(args.offset == 0, "A new upload starts at 0");
            let (token, upload) = begin(folder, args, to, &uploads, now)?;
            uploads.insert(token.clone(), upload);
            token
        }
    };
    let upload = uploads
        .get_mut(&token)
        .context("No such upload: it ended or stalled")?;
    let ok = (|| -> Result<()> {
        ensure!(
            upload.to == to && upload.size == args.size,
            "The upload is for another file"
        );
        ensure!(
            args.offset == upload.written,
            "A piece out of order: {} written, {} sent",
            upload.written,
            args.offset
        );
        ensure!(
            upload.written + piece.len() as u64 <= upload.size,
            "More than the file's size"
        );
        upload
            .file
            .write_all(piece)
            .context("Cannot write the file")?;
        upload.written += piece.len() as u64;
        upload.touched = Instant::now();
        Ok(())
    })();
    if let Err(error) = ok {
        if let Some(upload) = uploads.remove(&token) {
            let _ = fs::remove_file(&upload.path);
        }
        return Err(error);
    }
    if upload.written < upload.size {
        return Ok((token, None));
    }
    let upload = uploads.remove(&token).expect("held above");
    if let Err(error) = upload.file.sync_all() {
        let _ = fs::remove_file(&upload.path);
        return Err(error).context("Cannot sync the file");
    }
    Ok((token, Some(upload.path)))
}

/// A new upload's file, once the folder's old files are gone and it has room.
fn begin(
    folder: &Path,
    args: &Piece,
    to: &str,
    uploads: &HashMap<String, Upload>,
    now: SystemTime,
) -> Result<(String, Upload)> {
    let extension = args.extension;
    ensure!(
        (1..=16).contains(&extension.len())
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "A file extension is 1 to 16 letters and digits"
    );
    ensure!(
        !args.video || matches!(extension, "mp4" | "mov"),
        "A video is mp4 or mov"
    );
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
    {
        Ok(()) => {}
        Err(error) => return Err(error).context("Cannot create the files folder"),
    }
    let metadata = fs::symlink_metadata(folder)?;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == vendetta_protocol_rt::process::uid()
            && metadata.mode() & 0o7777 == 0o700,
        "The files folder must be this user's, mode 0700, and not a link"
    );
    let open: std::collections::HashSet<&Path> = uploads
        .values()
        .map(|upload| upload.path.as_path())
        .collect();
    let (mut count, mut bytes) = (0usize, 0u64);
    for entry in fs::read_dir(folder)?.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > LIFETIME);
        if old && metadata.is_file() && !open.contains(entry.path().as_path()) {
            let _ = fs::remove_file(entry.path());
        } else {
            count += 1;
            bytes += metadata.len();
        }
    }
    ensure!(
        count < MAX_FILES && args.size <= MAX_BYTES.saturating_sub(bytes),
        "This worker keeps too many of the owner's files; they expire after 24 hours"
    );
    let token = vendetta_protocol_rt::process::uuid()?;
    let prefix = if args.video { "video" } else { "document" };
    let path = folder.join(format!("{prefix}-{token}.{extension}"));
    let file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) => bail!("Cannot create {}: {error}", path.display()),
    };
    Ok((
        token,
        Upload {
            to: to.to_owned(),
            path,
            file,
            size: args.size,
            written: 0,
            touched: Instant::now(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece<'a>(
        upload: Option<&'a str>,
        offset: u64,
        size: u64,
        bytes: &[u8],
        extension: &'a str,
    ) -> (Piece<'a>, Vec<u8>) {
        (
            Piece {
                upload,
                offset,
                size,
                extension,
                video: false,
            },
            bytes.to_vec(),
        )
    }

    #[test]
    fn a_file_sent_in_pieces_is_written_whole_and_private() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        let (first, bytes) = piece(None, 0, 6, b"abc", "pdf");
        let (upload, path) = stage(&folder, &first, "agent", &bytes, now).unwrap();
        assert!(path.is_none());
        // Out of order: the upload ends, its file gone.
        let (wrong, bytes) = piece(Some(&upload), 1, 6, b"def", "pdf");
        assert!(stage(&folder, &wrong, "agent", &bytes, now).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let (first, bytes) = piece(None, 0, 6, b"abc", "pdf");
        let (upload, _) = stage(&folder, &first, "agent", &bytes, now).unwrap();
        let (last, bytes) = piece(Some(&upload), 3, 6, b"def", "pdf");
        let path = stage(&folder, &last, "agent", &bytes, now)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abcdef");
        assert!(path.starts_with(&folder));
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("document-")
        );
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&folder).unwrap().mode() & 0o777, 0o700);
        // Ended: no more pieces.
        let (more, bytes) = piece(Some(&upload), 6, 6, b"g", "pdf");
        assert!(stage(&folder, &more, "agent", &bytes, now).is_err());
    }

    #[test]
    fn unsafe_names_and_sizes_are_refused() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        for extension in ["", "../x", "p.df", "a".repeat(17).as_str()] {
            let (args, bytes) = piece(None, 0, 1, b"a", extension);
            assert!(
                stage(&folder, &args, "agent", &bytes, now).is_err(),
                "{extension:?}"
            );
        }
        let (mut video, bytes) = piece(None, 0, 1, b"a", "exe");
        video.video = true;
        assert!(stage(&folder, &video, "agent", &bytes, now).is_err());
        let (big, bytes) = piece(None, 0, MAX_FILE + 1, b"a", "zip");
        assert!(stage(&folder, &big, "agent", &bytes, now).is_err());
        let (short, bytes) = piece(None, 0, 1, b"ab", "zip");
        assert!(stage(&folder, &short, "agent", &bytes, now).is_err());
        // A day later, a finished file is gone when the next begins.
        let (one, bytes) = piece(None, 0, 1, b"a", "txt");
        let kept = stage(&folder, &one, "agent", &bytes, now)
            .unwrap()
            .1
            .unwrap();
        let (two, bytes) = piece(None, 0, 2, b"a", "txt");
        stage(
            &folder,
            &two,
            "agent",
            &bytes,
            now + LIFETIME + Duration::from_secs(1),
        )
        .unwrap();
        assert!(!kept.exists());
    }
    #[test]
    fn a_groups_file_is_only_its_members() {
        use vendetta_protocol::rpc::groups::{GroupFile, Member, Place};
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("group files");
        instance.set_var("XDG_STATE_HOME", directory.path());
        let _entered = instance.enter();
        let mut file = GroupFile {
            agent: "agent".into(),
            member: Member {
                group: "g".into(),
                no: 1,
                place: Place::Own {},
            },
            upload: None,
            offset: 0,
            size: 6,
            extension: "pdf".into(),
            data: STANDARD.encode("abc"),
        };
        let first = stage_for_group(&file, "g/1").unwrap();
        assert!(!first.whole && group_file("g/1", &first.upload).is_none());
        file.upload = Some(first.upload.clone());
        file.offset = 3;
        file.data = STANDARD.encode("def");
        let last = stage_for_group(&file, "g/1").unwrap();
        assert!(last.whole && last.upload == first.upload);
        let path = group_file("g/1", &last.upload).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"abcdef");
        // Another member's turn never carries it, nor one it does not have.
        assert_eq!(group_file("g/2", &last.upload), None);
        assert_eq!(group_file("g/1", "other"), None);
        fs::remove_file(&path).unwrap();
        assert_eq!(group_file("g/1", &last.upload), None);
    }
}
