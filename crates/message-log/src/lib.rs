//! The message log's store: every chat of one computer, in one SQLite database only its owner can
//! read. Rows get a place in their chat (`n`) and every change a number (`rev`), so a reader asks
//! for a page, then for "what changed after". It knows no harness, and no way to the coordinator:
//! whoever copies it follows [`Log::changes`] as an app does, and [`Copied`] keeps such a copy.
//!
//! One process has it open. A call that returned is on the disk, whole; one that did not left
//! nothing or all of it. Calling again with the same request or source adds nothing.

mod copy;
#[cfg(test)]
mod copy_tests;
mod delete;
mod disk;
mod read;
mod reader;
#[cfg(test)]
mod reader_tests;
#[cfg(test)]
mod session_tests;
mod sessions;
mod sums;
#[cfg(test)]
mod tests;
mod types;
mod whole;
mod write;

pub use copy::{Copied, Stands, Want};
pub use disk::{Fill, Room, Watch, free};
pub use sessions::{NewPiece, Owner, PIECE, Piece, SessionCopy, hash, pack};
pub use sums::{Sum, Sums};
pub use types::*;
pub use whole::{GoesOn, Part, Standing, Whole, is_made_up};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

/// The format of `schema.sql`, kept in the database's `user_version`.
const FORMAT: i64 = 1;

pub struct Log {
    db: Connection,
    disk: disk::Disk,
    files: PathBuf,
    /// This opening's, in the database from its first write on.
    epoch: String,
}

impl Log {
    /// Opens the log in `folder`, making both when missing, and finishes what a crash cut short.
    /// While another process has it open, this is [`Error::InUse`] at once. On a full disk it uses
    /// the room set aside, and leaves for later the deleting that needs more.
    pub fn open(folder: &Path, room: Room) -> Result<Self> {
        let disk = disk::Disk::new(folder, room);
        match Self::open_once(folder, room) {
            Err(error) if error.may_be_full() && disk.give_up_room()? => {
                Self::open_once(folder, room)
            }
            opened => opened,
        }
    }

    fn open_once(folder: &Path, room: Room) -> Result<Self> {
        let files = folder.join("files");
        for folder in [folder, &files] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
        }
        let path = folder.join("log.db");
        // Made here for its mode, which SQLite gives its other files too. An existing one is never
        // opened besides SQLite: closing it would drop SQLite's lock.
        match vendetta_safe_fs::write_private_new(&path, b"") {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            _ => fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?,
        }
        let mut db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.busy_timeout(Duration::ZERO)?;
        // Exclusive: one process, and no shared memory file. `auto_vacuum` lets a delete give its
        // room back to the disk; it holds only when set before the first table.
        db.execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE;
             PRAGMA auto_vacuum = INCREMENTAL;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA fullfsync = ON;
             PRAGMA checkpoint_fullfsync = ON;
             PRAGMA secure_delete = ON;",
        )?;
        let making = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match making.query_row("PRAGMA user_version", [], |row| row.get(0))? {
            0 => {
                making.execute_batch(include_str!("schema.sql"))?;
                making.execute_batch(
                    "INSERT INTO log (rev) VALUES (0);
                     INSERT INTO epoch (id, began) VALUES (lower(hex(randomblob(16))), 0);",
                )?;
                for file in fs::read_dir(&files)? {
                    making.execute(
                        "INSERT INTO found_file (hash) VALUES (?1)",
                        [file?.file_name().to_string_lossy()],
                    )?;
                }
                making.pragma_update(None, "user_version", FORMAT)?;
            }
            FORMAT => {}
            other => return Err(Error::Newer(other)),
        }
        // A message is asked for by its id alone, and those on their way across all chats.
        making.execute_batch(
            "CREATE INDEX IF NOT EXISTS row_request ON row (request) WHERE request IS NOT NULL;
             CREATE INDEX IF NOT EXISTS row_unsettled ON row (id)
                 WHERE state IN ('waiting', 'given');
             CREATE INDEX IF NOT EXISTS row_unconfirmed ON row (chat)
                 WHERE state = 'may_have_arrived';",
        )?;
        let epoch = making.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?;
        making.commit()?;
        fs::File::open(folder)?.sync_all()?;
        let mut log = Self {
            db,
            disk: disk::Disk::new(folder, room),
            files,
            epoch,
        };
        match log.finish_deletes() {
            // Deleted chats are out of sight already: the next delete or open removes the rest.
            Err(error) if error.may_be_full() && !log.disk.has_room() => {}
            done => done?,
        }
        log.disk.set_room_aside();
        Ok(log)
    }

    /// Whether there is room for more. What has a source that stays, as a session file does, is read
    /// in only then: it can wait, and would fill the room set aside for deleting.
    pub fn has_room(&self) -> Result<bool> {
        match self.disk.accepts() {
            Ok(()) => Ok(true),
            Err(Error::DiskFull) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Whether the database is whole. Reads all of it: for once a day.
    pub fn check(&self) -> Result<()> {
        let said: String = self
            .db
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if said == "ok" {
            Ok(())
        } else {
            Err(Error::Damaged)
        }
    }

    /// The bytes of a stored file, or none when it is not here.
    pub fn file(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        let known = self
            .db
            .prepare_cached("SELECT 1 FROM file WHERE hash = ?1")?
            .exists([hash])?;
        if !known {
            return Ok(None);
        }
        match fs::read(self.files.join(hash)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn begin(&mut self) -> Result<Transaction<'_>> {
        let writing = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        writing
            .prepare_cached(
                "INSERT INTO epoch (id, began) SELECT ?1, rev FROM log
                 WHERE NOT EXISTS (SELECT 1 FROM epoch WHERE id = ?1)",
            )?
            .execute([&self.epoch])?;
        Ok(writing)
    }
}

/// The chat's number in this database.
fn chat_no(db: &Connection, id: &str) -> Result<i64> {
    let no = db
        .prepare_cached("SELECT no FROM chat WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    match no {
        Some(no) => Ok(no),
        None if is_gone(db, id)? => Err(Error::Gone),
        None => Err(Error::NoChat),
    }
}

fn is_gone(db: &Connection, id: &str) -> Result<bool> {
    Ok(db
        .prepare_cached("SELECT 1 FROM gone WHERE id = ?1")?
        .exists([id])?)
}

/// Takes the next change number.
fn next_rev(db: &Connection) -> Result<i64> {
    Ok(db
        .prepare_cached("UPDATE log SET rev = rev + 1 RETURNING rev")?
        .query_row([], |row| row.get(0))?)
}
