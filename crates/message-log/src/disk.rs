//! Room on the disk: when new messages are turned away, and what is set aside for deleting.

use crate::types::{Error, Result};
use std::{
    fs, io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// How much room the log leaves, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    /// With less than this free, no new message is accepted.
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
        let disk = rustix::fs::statvfs(&self.folder)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// Whether a new message may still come in.
    pub fn accepts(&self) -> Result<()> {
        if self.free()? < self.room.accept {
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
