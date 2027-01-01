//! The files a message of the inbox names. Each was written for that message alone, into a private
//! media folder whose owner empties it of what is older than a day. So nothing is copied: while the
//! message waits its files are dated ahead, from when it is given they have their day, and one that
//! never goes takes them with it.

use super::State;
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, SystemTime},
};

/// How far ahead the files of a message that waits are dated: longer than a computer is off, and
/// not for ever, should a crash leave one that nothing names.
const AHEAD: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// An album and what it replies to.
const MOST: usize = 20;

/// Whether `path` is a file of a private media folder of this user's: no other is ever dated or
/// removed.
fn is_kept(path: &Path) -> bool {
    let owner = vendetta_protocol_rt::process::uid();
    let folder = path.parent().filter(|_| path.is_absolute());
    folder.is_some_and(|folder| {
        let name = folder.file_name().and_then(|name| name.to_str());
        name.is_some_and(vendetta_protocol::is_media_folder)
            && fs::symlink_metadata(folder).is_ok_and(|found| {
                found.is_dir() && found.uid() == owner && found.mode() & 0o777 == 0o700
            })
            && fs::symlink_metadata(path).is_ok_and(|found| found.is_file() && found.uid() == owner)
    })
}

/// Whether each of `files` is there for a message to name.
pub fn are_kept(files: &[String]) -> bool {
    files.len() <= MOST && files.iter().all(|file| is_kept(Path::new(file)))
}

/// Has `files` last as long as their message, now in `state`, needs them.
pub fn follow(state: State, files: &[String]) {
    for file in files {
        let path = Path::new(file);
        if !is_kept(path) {
            continue;
        }
        let done = match state {
            State::Waiting => date(path, SystemTime::now() + AHEAD),
            State::Given | State::Read | State::MayHaveArrived => date(path, SystemTime::now()),
            State::Cancelled | State::Refused => fs::remove_file(path),
        };
        if let Err(error) = done
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("Waiting messages: a message's file could not be kept or removed: {error}");
        }
    }
}

/// The files in `folder` and the media folders beside it that are still dated ahead.
pub(super) fn ahead(folder: &Path) -> Vec<String> {
    let now = SystemTime::now();
    let entries = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    let beside = folder.parent().into_iter().flat_map(entries);
    let media = beside.filter(|beside| {
        let name = beside.file_name();
        name.to_str()
            .is_some_and(vendetta_protocol::is_media_folder)
    });
    let files = media.flat_map(|media| entries(&media.path()));
    files
        .filter(|file| {
            let at = file.metadata().and_then(|found| found.modified());
            at.is_ok_and(|at| at > now) && is_kept(&file.path())
        })
        .filter_map(|file| file.path().into_os_string().into_string().ok())
        .collect()
}

fn date(path: &Path, at: SystemTime) -> io::Result<()> {
    let mut open = fs::OpenOptions::new();
    let file = open.read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    file.set_modified(at)
}
