//! The files that wait with a message of the inbox: those its text names, and a voice note's
//! recording. Each is on the disk before the message is taken, in a folder of the message's own
//! that no 24 hours empty, and goes once the message is given for good or dropped.

use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const VOICE: &str = "voice";
/// A folder no message names is one being taken now, or one a crash left: that goes after this.
const LEFT: Duration = Duration::from_secs(60 * 60);

fn all() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("inbox-files")
}

/// `request` is a sender's id of letters, digits, `-` and `_`: one name, and no path.
fn folder(request: &str) -> io::Result<PathBuf> {
    if !vendetta_protocol::rpc::conversation::SendMessage::is_request(request) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(all().join(request))
}

fn private(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
}

fn sync(folder: &Path) -> io::Result<()> {
    fs::File::open(folder)?.sync_all()
}

/// Copies `from`, which the disk does without taking more room where it can.
fn put(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to)?;
    fs::File::open(to)?.sync_all()
}

/// Keeps the `files` a message names, and its `voice` note, until [`release`].
pub fn keep(request: &str, files: &[String], voice: Option<&[u8]>) -> io::Result<()> {
    if files.is_empty() && voice.is_none() {
        return Ok(());
    }
    let folder = folder(request)?;
    // Of a try a crash cut short.
    release(request);
    private(&folder)?;
    let kept = (|| {
        for (number, file) in files.iter().enumerate() {
            let path = Path::new(file);
            let found = fs::symlink_metadata(path)?;
            if !path.is_absolute()
                || !found.is_file()
                || found.uid() != vendetta_protocol_rt::process::uid()
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            put(path, &folder.join(number.to_string()))?;
        }
        if let Some(voice) = voice {
            vendetta_safe_fs::write_private(&folder.join(VOICE), voice)?;
        }
        sync(&folder)?;
        sync(&all())
    })();
    if kept.is_err() {
        release(request);
    }
    kept
}

/// Has each file be where the message says, and stay there a day from now: its agent reads it by
/// that name.
pub fn put_back(request: &str, files: &[String]) -> io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let folder = folder(request)?;
    for (number, file) in files.iter().enumerate() {
        let path = Path::new(file);
        if !path.exists()
            && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        {
            private(parent)?;
            // Under its name only once it is whole.
            let part = parent.join(format!(".{}.{request}", name.to_string_lossy()));
            put(&folder.join(number.to_string()), &part)?;
            fs::rename(part, path)?;
        }
        fs::File::open(path)?.set_modified(SystemTime::now())?;
    }
    Ok(())
}

pub fn voice(request: &str) -> io::Result<Vec<u8>> {
    fs::read(folder(request)?.join(VOICE))
}

/// The message waits no more: what was kept for it goes.
pub fn release(request: &str) {
    let Ok(folder) = folder(request) else {
        return;
    };
    if let Err(error) = fs::remove_dir_all(&folder)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("Waiting messages: a message's files could not be removed: {error}");
    }
}

/// Removes what was kept for messages that are not `open` any more.
pub fn sweep(open: &HashSet<&str>) {
    let Ok(folders) = fs::read_dir(all()) else {
        return;
    };
    for entry in folders.flatten() {
        let old = entry
            .metadata()
            .and_then(|found| found.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= LEFT));
        if let Some(request) = entry.file_name().to_str()
            && old
            && !open.contains(request)
        {
            release(request);
        }
    }
}
