//! Room on the disk: when new messages are turned away, and what is set aside for deleting.

use crate::types::{Error, Result};
use std::{
    collections::HashMap,
    fs, io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

/// How much room the log leaves, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// With less than this free, no new message is accepted; with less than twice this, no harness's
    /// own file, so that the last room is the messages'.
    pub accept: u64,
    /// Set aside in a file of its own, and given up when a delete or an open finds the disk full.
    pub delete: u64,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            accept: 1_000_000_000,
            delete: 200_000_000,
        }
    }
}

impl Room {
    /// Whether the disk `folder` is on has room for a harness's own files.
    pub fn takes_files(self, folder: &Path) -> io::Result<bool> {
        match Disk::new(folder, self).accepts_files() {
            Ok(()) => Ok(true),
            Err(Error::DiskFull) => Ok(false),
            Err(error) => Err(io::Error::other(error)),
        }
    }
}

/// The bytes left on the disk `folder` is on.
pub fn free(folder: &Path) -> io::Result<u64> {
    let disk = rustix::fs::statvfs(folder)?;
    Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
}

pub(crate) struct Disk {
    folder: PathBuf,
    room: Room,
}

impl Disk {
    pub fn new(folder: &Path, room: Room) -> Self {
        Self {
            folder: folder.to_owned(),
            room,
        }
    }

    fn free(&self) -> io::Result<u64> {
        free(&self.folder)
    }

    /// Whether a new message may still come in.
    pub fn accepts(&self) -> Result<()> {
        if self.free()? < self.room.accept {
            return Err(Error::DiskFull);
        }
        Ok(())
    }

    /// Whether a harness's own files may still come in.
    pub fn accepts_files(&self) -> Result<()> {
        self.accepts_files_with(0)
    }

    /// The same when `bytes` more are written at once.
    pub fn accepts_files_with(&self, bytes: u64) -> Result<()> {
        if self.free()? < self.room.accept.saturating_mul(2).saturating_add(bytes) {
            return Err(Error::DiskFull);
        }
        Ok(())
    }

    pub fn has_room(&self) -> bool {
        self.set_aside().exists()
    }

    fn set_aside(&self) -> PathBuf {
        self.folder.join("room-for-deleting")
    }

    /// Sets the room for deleting aside, unless it is or the disk is too full for it: then a later
    /// open or delete does.
    pub fn set_room_aside(&self) {
        let path = self.set_aside();
        let there = fs::metadata(&path).is_ok_and(|file| file.len() == self.room.delete);
        if there || self.room.delete == 0 {
            return;
        }
        let fits = self
            .free()
            .is_ok_and(|free| free >= self.room.accept.saturating_add(self.room.delete));
        if !fits {
            return;
        }
        let made = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .and_then(|file| {
                let flags = rustix::fs::FallocateFlags::empty();
                Ok(rustix::fs::fallocate(&file, flags, 0, self.room.delete)?)
            });
        if made.is_err() {
            let _ = fs::remove_file(&path);
        }
    }

    /// Gives the room set aside back to the disk; whether there was any.
    pub fn give_up_room(&self) -> io::Result<bool> {
        match fs::remove_file(self.set_aside()) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// How full a disk is, for its owner to hear of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fill {
    Fine,
    /// There is time to make room.
    Low,
    /// Nothing more is taken.
    Full,
}

/// What each folder's owner heard, also when that cannot be noted: the disk is full, after all.
static HEARD: Mutex<Option<HashMap<PathBuf, Fill>>> = Mutex::new(None);

/// Tells once when a disk gets low, and once when it is full, across restarts too.
pub struct Watch {
    folder: PathBuf,
    /// With less than this free it is full.
    full: u64,
}

impl Watch {
    pub fn new(folder: &Path, full: u64) -> Self {
        Self {
            folder: folder.to_owned(),
            full,
        }
    }

    /// What the owner has not heard yet, with the bytes left: call [`Self::told`] once they have.
    pub fn look(&self) -> io::Result<Option<(Fill, u64)>> {
        let disk = rustix::fs::statvfs(&self.folder)?;
        let free = disk.f_bavail.saturating_mul(disk.f_frsize);
        let all = disk.f_blocks.saturating_mul(disk.f_frsize);
        let heard = {
            let heard = HEARD.lock().unwrap_or_else(PoisonError::into_inner);
            heard
                .as_ref()
                .and_then(|heard| heard.get(&self.folder).copied())
        };
        let known = match heard {
            Some(heard) => heard,
            None => match fs::read_to_string(self.note()) {
                Ok(note) if note == "full" => Fill::Full,
                Ok(_) => Fill::Low,
                Err(error) if error.kind() == io::ErrorKind::NotFound => Fill::Fine,
                Err(error) => return Err(error),
            },
        };
        let now = fill(free, all, self.full, known);
        if now < known {
            self.told(now)?;
        }
        Ok((now > known).then_some((now, free)))
    }

    /// Keeps that the owner heard of it.
    pub fn told(&self, fill: Fill) -> io::Result<()> {
        HEARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_default()
            .insert(self.folder.clone(), fill);
        match fill {
            Fill::Fine => match fs::remove_file(self.note()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            Fill::Low => vendetta_safe_fs::write_private(&self.note(), b"low"),
            Fill::Full => vendetta_safe_fs::write_private(&self.note(), b"full"),
        }
    }

    fn note(&self) -> PathBuf {
        self.folder.join("disk-warned")
    }
}

/// Low is under 20 GB or a tenth of the disk, whichever is less, but not less than where session
/// files are turned away; it is over once a quarter more
/// than that is free, so that a disk at the edge is not told of again and again.
fn fill(free: u64, all: u64, full: u64, known: Fill) -> Fill {
    let low = (all / 10).min(20_000_000_000).max(full.saturating_mul(2));
    let past = |edge: u64, fill: Fill| {
        free < if known >= fill {
            edge.saturating_add(edge / 4)
        } else {
            edge
        }
    };
    if past(full, Fill::Full) {
        Fill::Full
    } else if past(low, Fill::Low) {
        Fill::Low
    } else {
        Fill::Fine
    }
}

#[test]
fn a_disk_is_told_of_once_at_each_step() {
    let folder = tempfile::tempdir().unwrap();
    let full = Watch::new(folder.path(), u64::MAX);
    let (fill_now, _) = full.look().unwrap().unwrap();
    assert_eq!(fill_now, Fill::Full);
    // Until the owner has heard it.
    assert!(full.look().unwrap().is_some());
    full.told(Fill::Full).unwrap();
    assert_eq!(full.look().unwrap(), None);
    // Also when that could not be noted.
    fs::remove_file(full.note()).unwrap();
    let again = Watch::new(folder.path(), u64::MAX);
    assert_eq!(again.look().unwrap(), None);

    const GB: u64 = 1_000_000_000;
    let after = |free: u64, known| fill(free * GB, 1000 * GB, 2 * GB, known);
    assert_eq!(after(21, Fill::Fine), Fill::Fine);
    assert_eq!(after(19, Fill::Fine), Fill::Low);
    assert_eq!(after(21, Fill::Low), Fill::Low);
    assert_eq!(after(26, Fill::Low), Fill::Fine);
    assert_eq!(after(1, Fill::Low), Fill::Full);
    assert_eq!(after(3, Fill::Full), Fill::Low);
    // A small disk is low later.
    assert_eq!(fill(5 * GB, 40 * GB, 2 * GB, Fill::Fine), Fill::Fine);
    assert_eq!(fill(4 * GB - 1, 20 * GB, 2 * GB, Fill::Fine), Fill::Low);
}
