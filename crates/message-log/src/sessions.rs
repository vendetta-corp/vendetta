//! The harness's own files of a chat, copied whole beside the copy of its log: what a conversation
//! needs to go on elsewhere. They come in pieces, each packed with gzip and known by the hash of
//! what is in it, so that a file that grew sends only what is new, and one written anew is sent
//! again from its first piece that differs.
//!
//! The packed pieces of a file follow each other in one file, which `gunzip` reads as it is. A
//! file stays when its home has it no more, and goes with its chat.

use crate::{Copied, Log, chat_no, types::*};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{self, Read as _, Write as _},
    os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub(crate) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS session (
    no       INTEGER PRIMARY KEY AUTOINCREMENT, -- what its packed file is called
    chat     TEXT NOT NULL,                     -- chat.id
    name     TEXT NOT NULL,                     -- its path within the harness's folder
    size     INTEGER NOT NULL,
    packed   INTEGER NOT NULL,
    modified INTEGER,                           -- as its home said, once all of it is here
    UNIQUE (chat, name)
);
CREATE TABLE IF NOT EXISTS session_piece (
    session INTEGER NOT NULL,
    start   INTEGER NOT NULL,
    size    INTEGER NOT NULL,
    packed  INTEGER NOT NULL,
    hash    TEXT NOT NULL,
    PRIMARY KEY (session, start)
) WITHOUT ROWID;";

/// The most of a file one piece holds.
pub const PIECE: usize = 256 * 1024;

/// A session file as the copy has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCopy {
    pub name: String,
    pub size: u64,
    /// None while the rest is still to come.
    pub modified: Option<i64>,
}

/// Which bytes of a file a piece holds, by the hash of them unpacked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub size: u64,
    pub hash: String,
}

/// The next piece of a file, packed ([`pack`]).
pub struct NewPiece<'a> {
    pub hash: &'a str,
    pub packed: &'a [u8],
}

/// SHA-256, in hex.
pub fn hash(bytes: &[u8]) -> String {
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

pub fn pack(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed.write_all(bytes)?;
    packed.finish()
}

/// What `packed` holds, unless that is more than a piece.
fn unpack(packed: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut unpacked = GzDecoder::new(packed).take(PIECE as u64 + 1);
    unpacked.read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() <= PIECE).then_some(bytes)
}

impl Copied {
    /// The files of `chat` that are here.
    pub fn session_files(&self, chat: &str) -> Result<Vec<SessionCopy>> {
        let log = self.log();
        chat_no(&log.db, chat)?;
        let mut files = log.db.prepare_cached(
            "SELECT name, size, modified FROM session WHERE chat = ?1 ORDER BY name",
        )?;
        let files = files.query_map([chat], |row| {
            Ok(SessionCopy {
                name: row.get(0)?,
                size: row.get::<_, i64>(1)?.cast_unsigned(),
                modified: row.get(2)?,
            })
        })?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }

    /// The pieces of a file, in order; none of one that is not here.
    pub fn session_pieces(&self, chat: &str, name: &str) -> Result<Vec<Piece>> {
        let mut pieces = self.log().db.prepare_cached(
            "SELECT piece.size, hash FROM session_piece AS piece JOIN session ON no = session
             WHERE chat = ?1 AND name = ?2 ORDER BY start",
        )?;
        let pieces = pieces.query_map([chat, name], |row| {
            Ok(Piece {
                size: row.get::<_, i64>(0)?.cast_unsigned(),
                hash: row.get(1)?,
            })
        })?;
        Ok(pieces.collect::<rusqlite::Result<_>>()?)
    }

    /// Puts `piece` at `from` in a file of `chat`, which ends there from now on: what was after it
    /// goes. With `modified` that was the last. A place that is no piece's end, or a piece that is
    /// not what its hash says, is [`Error::NotNext`]; with too little room no piece is taken. A
    /// packed file that is not all there is [`Error::Damaged`], until [`check`] at the next open.
    pub fn put_session(
        &mut self,
        chat: &str,
        name: &str,
        from: u64,
        piece: Option<&NewPiece>,
        modified: Option<i64>,
    ) -> Result<()> {
        let log = self.log_mut();
        chat_no(&log.db, chat)?;
        let from = i64::try_from(from).map_err(|_| Error::NotNext)?;
        let known: Option<(i64, i64, i64)> = log
            .db
            .prepare_cached("SELECT no, size, packed FROM session WHERE chat = ?1 AND name = ?2")?
            .query_row([chat, name], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let bytes = match piece {
            Some(piece) => {
                log.disk.accepts_files()?;
                let bytes = holds(piece.packed, piece.hash);
                Some(bytes.ok_or(Error::NotNext)?.len() as i64)
            }
            None => None,
        };
        if let Some((no, _, packed)) = known
            && from > 0
            && stored(log, no)? < packed
        {
            return Err(Error::Damaged);
        }
        let (no, mut packed) = match known {
            Some((no, size, packed)) if size == from => (no, packed),
            Some((no, size, _)) if from < size => (no, cut(log, no, from)?),
            None if from == 0 => {
                log.db.execute(
                    "INSERT INTO session (chat, name, size, packed) VALUES (?1, ?2, 0, 0)",
                    [chat, name],
                )?;
                (log.db.last_insert_rowid(), 0)
            }
            _ => return Err(Error::NotNext),
        };
        let mut size = from;
        let path = folder(log).join(no.to_string());
        if let (Some(piece), Some(bytes)) = (piece, bytes) {
            if from == 0 {
                fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(folder(log))?;
            }
            // On the disk before the row that says so.
            let file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)?;
            file.set_len(packed.cast_unsigned())?;
            file.write_all_at(piece.packed, packed.cast_unsigned())?;
            file.sync_data()?;
            if from == 0 {
                fs::File::open(folder(log))?.sync_all()?;
            }
            size += bytes;
            packed += piece.packed.len() as i64;
        }
        let writing = log.db.transaction()?;
        if let Some(piece) = piece {
            writing
                .prepare_cached(
                    "INSERT INTO session_piece (session, start, size, packed, hash)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                )?
                .execute(params![
                    no,
                    from,
                    size - from,
                    piece.packed.len() as i64,
                    piece.hash
                ])?;
        }
        writing
            .prepare_cached(
                "UPDATE session SET size = ?2, packed = ?3, modified = ?4 WHERE no = ?1",
            )?
            .execute(params![no, size, packed, modified])?;
        Ok(writing.commit()?)
    }

    /// Writes a file out as its home had it. Bytes that are not what came are [`Error::Damaged`].
    pub fn read_session(&self, chat: &str, name: &str, to: &mut impl io::Write) -> Result<()> {
        let log = self.log();
        let no: Option<i64> = log
            .db
            .query_row(
                "SELECT no FROM session WHERE chat = ?1 AND name = ?2",
                [chat, name],
                |row| row.get(0),
            )
            .optional()?;
        let no = no.ok_or(Error::NoRow)?;
        let mut pieces = log
            .db
            .prepare("SELECT packed, hash FROM session_piece WHERE session = ?1 ORDER BY start")?;
        let mut pieces = pieces.query([no])?;
        let mut file = None;
        while let Some(piece) = pieces.next()? {
            let file = match &mut file {
                Some(file) => file,
                none => none.insert(fs::File::open(folder(log).join(no.to_string()))?),
            };
            let mut packed = vec![0; row_len(piece.get(0)?)?];
            file.read_exact(&mut packed)?;
            let bytes = holds(&packed, piece.get_ref(1)?.as_str().unwrap_or_default());
            to.write_all(&bytes.ok_or(Error::Damaged)?)?;
        }
        Ok(())
    }
}

fn row_len(len: i64) -> Result<usize> {
    usize::try_from(len).map_err(|_| Error::Damaged)
}

/// Leaves the pieces before `from`, which one ends at; how long they are, packed. Later pieces go
/// over what is cut off, so that it was cut is on the disk first, unlike all else of a copy.
fn cut(log: &mut Log, no: i64, from: i64) -> Result<i64> {
    let fits = from == 0
        || log
            .db
            .prepare_cached("SELECT 1 FROM session_piece WHERE session = ?1 AND start = ?2")?
            .exists([no, from])?;
    if !fits {
        return Err(Error::NotNext);
    }
    log.db.pragma_update(None, "synchronous", "FULL")?;
    let done = (|| -> Result<i64> {
        let writing = log.db.transaction()?;
        writing.execute(
            "DELETE FROM session_piece WHERE session = ?1 AND start >= ?2",
            [no, from],
        )?;
        let packed = writing.query_row(
            "SELECT coalesce(sum(packed), 0) FROM session_piece WHERE session = ?1",
            [no],
            |row| row.get(0),
        )?;
        writing.execute(
            "UPDATE session SET size = ?2, packed = ?3, modified = NULL WHERE no = ?1",
            [no, from, packed],
        )?;
        writing.commit()?;
        Ok(packed)
    })();
    log.db.pragma_update(None, "synchronous", "NORMAL")?;
    let packed = done?;
    match fs::OpenOptions::new()
        .write(true)
        .open(folder(log).join(no.to_string()))
    {
        Ok(file) => file.set_len(packed.cast_unsigned())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(packed)
}

/// How long the packed file `no` is.
fn stored(log: &Log, no: i64) -> Result<i64> {
    match fs::metadata(folder(log).join(no.to_string())) {
        Ok(file) => Ok(file.len().cast_signed()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error.into()),
    }
}

/// Finds the files that are shorter than their rows say, or gone, as after a backup was put back.
/// Of each it leaves the first pieces that are what their hashes say, for the file may be an older
/// one, and no row where there is none: its home sends the rest again. How many files that were.
pub(crate) fn check(log: &mut Log) -> Result<usize> {
    let all: Vec<(i64, i64)> = log
        .db
        .prepare("SELECT no, packed FROM session")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut short = 0;
    for (no, packed) in all {
        if stored(log, no)? >= packed {
            continue;
        }
        short += 1;
        let from = whole_until(log, no)?;
        cut(log, no, from)?;
        if from == 0 {
            log.db.execute("DELETE FROM session WHERE no = ?1", [no])?;
        }
    }
    Ok(short)
}

/// Where the first piece starts that the packed file `no` does not hold as its hash says.
fn whole_until(log: &Log, no: i64) -> Result<i64> {
    let mut file = match fs::File::open(folder(log).join(no.to_string())) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    let mut pieces = log.db.prepare(
        "SELECT start, packed, hash FROM session_piece WHERE session = ?1 ORDER BY start",
    )?;
    let mut pieces = pieces.query([no])?;
    while let Some(piece) = pieces.next()? {
        let mut packed = vec![0; row_len(piece.get(1)?)?];
        match file.read_exact(&mut packed) {
            Err(error) if error.kind() != io::ErrorKind::UnexpectedEof => return Err(error.into()),
            Ok(()) if holds(&packed, piece.get_ref(2)?.as_str().unwrap_or_default()).is_some() => {}
            _ => return Ok(piece.get(0)?),
        }
    }
    // Its rows say more than its pieces do.
    Ok(0)
}

/// What `packed` holds, when that is what `known` is the hash of.
fn holds(packed: &[u8], known: &str) -> Option<Vec<u8>> {
    unpack(packed).filter(|bytes| hash(bytes) == known)
}

fn folder(log: &Log) -> PathBuf {
    let folder: &Path = &log.files;
    folder.with_file_name("sessions")
}

/// Removes the files of chats that are here no more.
pub(crate) fn sweep(log: &Log) -> Result<()> {
    let gone = log.db.execute(
        "DELETE FROM session WHERE chat NOT IN (SELECT id FROM chat)",
        [],
    )?;
    if gone > 0 {
        log.db.execute(
            "DELETE FROM session_piece WHERE session NOT IN (SELECT no FROM session)",
            [],
        )?;
    }
    let files = match fs::read_dir(folder(log)) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let named: HashSet<String> = log
        .db
        .prepare("SELECT no FROM session")?
        .query_map([], |row| Ok(row.get::<_, i64>(0)?.to_string()))?
        .collect::<rusqlite::Result<_>>()?;
    for file in files {
        let file = file?;
        let kept = (file.file_name().to_str()).is_some_and(|name| named.contains(name));
        if !kept {
            fs::remove_file(file.path())?;
        }
    }
    Ok(())
}
