//! Files the owner sends from an app whose disk is not the one they are needed on: written in
//! pieces in a private media folder, and kept a day. A worker's is in its notifications directory
//! ([`folder`]), which marks them as the owner's uploads; the message that names them goes on its
//! own. The photos of a first message saved here are kept beside them ([`keep_image`]), and the files
//! of a group's turn, whose names say which turn has them ([`Turn`]). Once a message is taken, the
//! names of its files say whose they are ([`name_for`]).

use super::message_log::attached;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};
use vendetta_message_log::{NewFile, State};
use vendetta_protocol::rpc::{
    group_chats::MAX_FILES as MAX_ATTACHED,
    people::{MAX_STAGED_PIECE, StageAgentFile, StagedAgentFile},
};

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
    /// The agent process it is for (pid and start): each piece may come
    /// with another handle, on another connection.
    agent: String,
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

/// The folder a worker's are written in.
pub fn folder() -> PathBuf {
    vendetta_protocol_rt::agent_files()
}

/// The turn of a group's member that a file is staged for.
pub struct Turn<'a> {
    pub group: &'a str,
    pub no: u32,
    pub turn: &'a str,
}

impl Turn<'_> {
    /// What the names of its files begin with, no other turn's do.
    fn prefix(&self) -> String {
        let whose = format!("{}:{}:{}", self.no, self.turn, self.group);
        format!("turn-{:x}", Sha256::digest(whose.as_bytes()))
    }

    /// [`stage`] for this turn alone.
    pub fn stage(
        &self,
        folder: &Path,
        args: &StageAgentFile,
        now: SystemTime,
    ) -> Result<StagedAgentFile> {
        let prefix = self.prefix();
        stage_as(folder, args, &prefix, Some(&prefix), now)
    }

    /// Whether each of `files` was staged in `folder` for this turn, and is still there.
    pub fn has(&self, folder: &Path, files: &[String]) -> bool {
        let prefix = format!("{}-", self.prefix());
        let is_its = |file: &String| {
            let path = Path::new(file);
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with(&prefix) && folder.join(name) == path)
        };
        files.iter().all(is_its) && attached::are_kept(files)
    }
}

/// Writes one piece of `args`' file in `folder`. All pieces of a file name the same `process`.
pub fn stage(
    folder: &Path,
    args: &StageAgentFile,
    process: &str,
    now: SystemTime,
) -> Result<StagedAgentFile> {
    stage_as(folder, args, process, None, now)
}

/// [`stage`], the file's name beginning with `prefix`, or with what it is.
fn stage_as(
    folder: &Path,
    args: &StageAgentFile,
    process: &str,
    prefix: Option<&str>,
    now: SystemTime,
) -> Result<StagedAgentFile> {
    let piece = &STANDARD
        .decode(&args.data)
        .context("A piece that is not base64")?;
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
    let token = match &args.upload {
        Some(token) => token.clone(),
        None => {
            ensure!(args.offset == 0, "A new upload starts at 0");
            let (token, upload) = begin(folder, args, (process, prefix), &uploads, now)?;
            uploads.insert(token.clone(), upload);
            token
        }
    };
    let upload = uploads
        .get_mut(&token)
        .context("No such upload: it ended or stalled")?;
    let ok = (|| -> Result<()> {
        ensure!(
            upload.agent == process && upload.size == args.size,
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
        return Ok(StagedAgentFile {
            id: args.id.clone(),
            upload: token,
            path: None,
        });
    }
    let upload = uploads.remove(&token).expect("held above");
    finish(&upload.file, &upload.path)?;
    Ok(StagedAgentFile {
        id: args.id.clone(),
        upload: token,
        path: Some(upload.path),
    })
}

/// What was staged in `folder` for a message of a group, for its log to keep. The files stay where
/// they are, so that a message whose answer was lost can be sent again.
pub fn read(folder: &Path, paths: &[String]) -> Result<Vec<NewFile>> {
    let gone = "group_files: A file of the message is not there any more. Attach it again";
    ensure!(
        paths.len() <= MAX_ATTACHED,
        "group_invalid: A message has at most {MAX_ATTACHED} files"
    );
    let is_in = |path: &String| Path::new(path).parent() == Some(folder);
    ensure!(paths.iter().all(is_in) && attached::are_kept(paths), gone);
    // They are held in memory until they are in the log.
    let mut left = MAX_FILE;
    let read = |path: &String| {
        let path = Path::new(path);
        let size = fs::symlink_metadata(path).context(gone)?.len();
        ensure!(
            size <= left,
            "group_invalid: The files of the message are too big together"
        );
        left -= size;
        Ok(NewFile {
            bytes: vendetta_safe_fs::read_regular_bytes(path, size).context(gone)?,
            media_type: vendetta_media::file::media_type(path).to_owned(),
        })
    };
    paths.iter().map(read).collect()
}

/// Removes files that [`stage`] wrote in `folder`, once they are kept elsewhere.
pub fn forget(folder: &Path, paths: &[String]) {
    for path in paths.iter().map(Path::new) {
        if path.parent() == Some(folder) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Keeps `image` whole in the folder, for a message saved here: its path.
pub fn keep_image(image: &vendetta_media::Image) -> Result<PathBuf> {
    keep(&folder(), image, SystemTime::now())
}

fn keep(folder: &Path, image: &vendetta_media::Image, now: SystemTime) -> Result<PathBuf> {
    let (bytes, extension) = (image.bytes(), image.extension());
    let (_, path, mut file) = {
        let uploads = UPLOADS.lock().unwrap();
        create(
            folder,
            ("image", extension),
            bytes.len() as u64,
            &uploads,
            now,
        )?
    };
    if let Err(error) = file.write_all(bytes) {
        let _ = fs::remove_file(&path);
        return Err(error).context("Cannot write the photo");
    }
    finish(&file, &path)?;
    Ok(path)
}

/// Files renamed by [`name_for`]: where each was, and where it is.
#[derive(Default)]
pub struct Named(Vec<(String, String)>);

impl Named {
    /// `text` with the files it names named anew, as they stand or as JSON quotes them.
    pub fn text(&self, text: &str) -> String {
        let quoted = |path: &str| {
            let quoted = vendetta_protocol::prompt_lines::quoted_json(path);
            quoted[1..quoted.len() - 1].to_owned()
        };
        self.0.iter().fold(text.to_owned(), |text, (was, is)| {
            text.replace(&quoted(was), &quoted(is)).replace(was, is)
        })
    }

    /// Has them where they were: their message was not taken.
    pub fn undo(self) {
        for (was, is) in self.0 {
            let _ = fs::rename(is, was);
        }
    }
}

/// Where [`name_for`] moves the file `was` to: the same each time.
fn named_for(folder: &Path, prefix: &str, was: &Path) -> Option<PathBuf> {
    let name = was.file_name()?.to_str()?;
    Some(folder.join(format!("{prefix}{name}")))
}

fn is_kept(path: &Path) -> bool {
    (path.to_str()).is_some_and(|path| attached::are_kept(&[path.to_owned()]))
}

/// Whether `was` went to `is` for a try of its message that ended before that was saved, or is
/// being saved.
fn went(was: &Path, is: &Path) -> bool {
    fs::symlink_metadata(was).is_err() && is_kept(is)
}

/// Whether each of `files` is there for a message to the conversation `key`, or went to its agent's
/// name in an earlier try.
pub fn are_there(folder: &Path, key: (&str, &str), files: &[String]) -> bool {
    let prefix = vendetta_protocol_rt::agent_files_prefix(key.0, key.1);
    let is_there = |file: &String| {
        let was = Path::new(file);
        is_kept(was) || named_for(folder, &prefix, was).is_some_and(|is| went(was, &is))
    };
    attached::are_kept(files) || files.len() <= MAX_ATTACHED && files.iter().all(is_there)
}

/// Moves the `files` of a message to `folder` under names of the agent of the conversation `key`: by
/// those alone its harness lets it read them unasked. One that can't be moved stays as it is, and
/// its agent asks; one that an earlier try moved is named as it is now.
pub fn name_for(folder: &Path, key: (&str, &str), files: &mut [String], now: SystemTime) -> Named {
    let prefix = vendetta_protocol_rt::agent_files_prefix(key.0, key.1);
    let uploads = UPLOADS.lock().unwrap();
    let mut named = Vec::new();
    for file in files {
        let was = PathBuf::from(&*file);
        let Some(is) = named_for(folder, &prefix, &was) else {
            continue;
        };
        let inside = was.parent() == Some(folder);
        let name = was.file_name().and_then(|name| name.to_str());
        let has_its = inside && name.is_some_and(|name| name.starts_with(&prefix));
        let went = went(&was, &is);
        if has_its || !went && !is_kept(&was) {
            continue;
        }
        let moved = (|| -> Result<()> {
            if went {
                return Ok(());
            }
            if !inside {
                let size = fs::symlink_metadata(&was)?.len();
                make_room(folder, size, &uploads, now)?;
            }
            ensure!(!is.try_exists()?, "There is such a file");
            Ok(fs::rename(&was, &is)?)
        })();
        if let Err(error) = moved {
            eprintln!("A message's file could not be moved to its agent's: {error}");
            continue;
        }
        let path = is.to_string_lossy().into_owned();
        // From now, or the room made for the next one would take an old one.
        attached::follow(State::Given, std::slice::from_ref(&path));
        named.push((std::mem::replace(file, path.clone()), path));
    }
    Named(named)
}

/// Has the whole `file` at `path` last, or removes it.
fn finish(file: &File, path: &Path) -> Result<()> {
    let folder = path.parent().context("A file without a folder")?;
    let synced = file
        .sync_all()
        .and_then(|()| File::open(folder)?.sync_all());
    if synced.is_err() {
        let _ = fs::remove_file(path);
    }
    synced.context("Cannot sync the file")
}

/// A new upload and its file.
fn begin(
    folder: &Path,
    args: &StageAgentFile,
    (process, prefix): (&str, Option<&str>),
    uploads: &HashMap<String, Upload>,
    now: SystemTime,
) -> Result<(String, Upload)> {
    let extension = &args.extension;
    ensure!(
        (1..=16).contains(&extension.len())
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "A file extension is 1 to 16 letters and digits"
    );
    ensure!(
        !args.video || matches!(extension.as_str(), "mp4" | "mov"),
        "A video is mp4 or mov"
    );
    let kind = if args.video { "video" } else { "document" };
    let prefix = prefix.unwrap_or(kind);
    let (token, path, file) = create(folder, (prefix, extension), args.size, uploads, now)?;
    Ok((
        token,
        Upload {
            agent: process.to_owned(),
            path,
            file,
            size: args.size,
            written: 0,
            touched: Instant::now(),
        },
    ))
}

/// Has the folder there and private, its old files gone, with room for `size` bytes more; none of
/// `uploads`, still under way, is old.
fn make_room(
    folder: &Path,
    size: u64,
    uploads: &HashMap<String, Upload>,
    now: SystemTime,
) -> Result<()> {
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
        count < MAX_FILES && size <= MAX_BYTES.saturating_sub(bytes),
        "This worker keeps too many of the owner's files; they expire after 24 hours"
    );
    Ok(())
}

/// An empty private file for `size` bytes, named by its `prefix`, token and `extension`.
fn create(
    folder: &Path,
    (prefix, extension): (&str, &str),
    size: u64,
    uploads: &HashMap<String, Upload>,
    now: SystemTime,
) -> Result<(String, PathBuf, File)> {
    make_room(folder, size, uploads, now)?;
    let token = vendetta_protocol_rt::process::uuid()?;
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
    Ok((token, path, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    fn piece(
        upload: Option<&str>,
        offset: u64,
        size: u64,
        bytes: &[u8],
        extension: &str,
    ) -> StageAgentFile {
        StageAgentFile {
            id: "agent".into(),
            upload: upload.map(str::to_owned),
            offset,
            size,
            data: STANDARD.encode(bytes),
            video: false,
            extension: extension.into(),
        }
    }

    #[test]
    fn a_file_sent_in_pieces_is_written_whole_and_private() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        let first = piece(None, 0, 6, b"abc", "pdf");
        let staged = stage(&folder, &first, "agent", now).unwrap();
        assert!(staged.path.is_none());
        // Out of order: the upload ends, its file gone.
        let wrong = piece(Some(&staged.upload), 1, 6, b"def", "pdf");
        assert!(stage(&folder, &wrong, "agent", now).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let first = piece(None, 0, 6, b"abc", "pdf");
        let staged = stage(&folder, &first, "agent", now).unwrap();
        let last = piece(Some(&staged.upload), 3, 6, b"def", "pdf");
        let path = stage(&folder, &last, "agent", now).unwrap().path.unwrap();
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
        let more = piece(Some(&staged.upload), 6, 6, b"g", "pdf");
        assert!(stage(&folder, &more, "agent", now).is_err());
    }

    #[test]
    fn a_photo_is_kept_beside_an_open_upload() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        let whole = piece(None, 0, 1, b"a", "txt");
        let old = stage(&folder, &whole, "agent", now).unwrap();
        let first = piece(None, 0, 6, b"abc", "pdf");
        let open = stage(&folder, &first, "agent", now).unwrap();
        let photo = STANDARD.decode(PNG).unwrap();
        let image = vendetta_media::Image::from_bytes(photo).unwrap();
        let later = now + LIFETIME + Duration::from_secs(1);
        let path = keep(&folder, &image, later).unwrap();
        assert_eq!(fs::read(&path).unwrap(), image.bytes());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(!old.path.unwrap().exists(), "a day old");
        // The one still being sent goes on.
        let last = piece(Some(&open.upload), 3, 6, b"def", "pdf");
        let whole = stage(&folder, &last, "agent", now).unwrap();
        assert_eq!(fs::read(whole.path.unwrap()).unwrap(), b"abcdef");
    }

    #[test]
    fn a_messages_files_get_their_agents_name() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        let whole = piece(None, 0, 1, b"a", "txt");
        let staged = stage(&folder, &whole, "agent", now).unwrap().path.unwrap();
        // One from a plugin's own folder.
        let app = directory.path().join("messaging \"app\".media");
        fs::DirBuilder::new().mode(0o700).create(&app).unwrap();
        let photo = app.join("image-1.png");
        fs::write(&photo, b"b").unwrap();
        // Both were there for days.
        let another = app.join("image-3.png");
        fs::write(&another, b"d").unwrap();
        for old in [&photo, &another] {
            let file = File::open(old).unwrap();
            file.set_modified(now - LIFETIME * 2).unwrap();
        }
        // A link, and a file of nobody's, are left alone.
        let link = app.join("image-2.png");
        std::os::unix::fs::symlink(&photo, &link).unwrap();
        let outside = directory.path().join("notes.txt");
        fs::write(&outside, b"c").unwrap();

        let paths = [&staged, &photo, &another, &link, &outside];
        let before = paths.map(|path| path.to_str().unwrap().to_owned());
        let quoted = |path: &String| vendetta_protocol::prompt_lines::quoted_json(path);
        let says = |files: &[String]| files.iter().map(quoted).collect::<Vec<_>>().join(", ");
        let mut files = before.clone();
        let key = ("claude", "one");
        let named = name_for(&folder, key, &mut files, now);
        assert_eq!(named.text(&says(&before)), says(&files));
        assert_eq!(named.text(&before[1]), files[1]);
        assert_eq!(files[3..], before[3..]);
        let prefix = vendetta_protocol_rt::agent_files_prefix("claude", "one");
        for (file, holds) in files.iter().zip([b"a", b"b", b"d"]) {
            let path = Path::new(file);
            assert_eq!(path.parent(), Some(&*folder));
            assert!(
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(&prefix)
            );
            assert_eq!(fs::read(path).unwrap(), holds);
        }
        assert!(!staged.exists() && !photo.exists() && !another.exists());
        // Named again they stay.
        let names = files.clone();
        name_for(&folder, key, &mut files, now).undo();
        assert_eq!(files, names);
        named.undo();
        assert!(staged.exists() && photo.exists() && another.exists());
        // A try that ended before its message was saved: the next one finds them.
        drop(name_for(&folder, key, &mut before.clone()[..3], now));
        assert!(!staged.exists() && are_there(&folder, key, &before[..3]));
        assert!(!are_there(&folder, ("claude", "two"), &before[..3]));
        assert!(!are_there(&folder, key, &before));
        let mut again = before.clone();
        let named = name_for(&folder, key, &mut again, now);
        assert_eq!(again, names);
        assert_eq!(named.text(&says(&before)), says(&names));
        named.undo();
        assert!(staged.exists() && photo.exists() && another.exists());
        // No other conversation's begin so, one whose id begins alike neither.
        let other = vendetta_protocol_rt::agent_files_prefix("claude", "one-more");
        assert!(!other.starts_with(&prefix) && !prefix.starts_with(&other));
    }

    #[test]
    fn unsafe_names_and_sizes_are_refused() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let folder = directory.path().join("worker-files.media");
        let now = SystemTime::now();
        for extension in ["", "../x", "p.df", "a".repeat(17).as_str()] {
            let args = piece(None, 0, 1, b"a", extension);
            assert!(
                stage(&folder, &args, "agent", now).is_err(),
                "{extension:?}"
            );
        }
        let mut video = piece(None, 0, 1, b"a", "exe");
        video.video = true;
        assert!(stage(&folder, &video, "agent", now).is_err());
        let big = piece(None, 0, MAX_FILE + 1, b"a", "zip");
        assert!(stage(&folder, &big, "agent", now).is_err());
        let short = piece(None, 0, 1, b"ab", "zip");
        assert!(stage(&folder, &short, "agent", now).is_err());
        // A day later, a finished file is gone when the next begins.
        let one = piece(None, 0, 1, b"a", "txt");
        let kept = stage(&folder, &one, "agent", now).unwrap().path.unwrap();
        let two = piece(None, 0, 2, b"a", "txt");
        stage(
            &folder,
            &two,
            "agent",
            now + LIFETIME + Duration::from_secs(1),
        )
        .unwrap();
        assert!(!kept.exists());
    }
}
