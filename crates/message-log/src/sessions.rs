//! The harness's own files of a chat, copied whole beside the copy of its log: what a conversation
//! needs to go on elsewhere. They come in pieces, each packed with gzip and known by the hash of
//! what is in it, so that a file that grew sends only what is new, and one written anew is sent
//! again from its first piece that differs.
//!
//! The packed pieces of a file follow each other in one file, which `gunzip` reads as it is. A
//! file stays when its home has it no more, and goes with its chat.
//!
//! One that is here whole stays so while a newer version of it comes, which may stop at any piece:
//! that is a file of its own until it is whole, and takes the place of the other then. One that only
//! grew is appended to.
//!
//! What the conversations of a project share, as its memory, is here once: under its folder, which
//! each of its chats here names. It is as its home has it now, and goes with the last of them.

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
    chat     TEXT NOT NULL,                     -- chat.id, a folder's key, or [`next`]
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
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS session_folder (
    chat   TEXT PRIMARY KEY, -- chat.id
    folder TEXT NOT NULL     -- where its home keeps what its project's chats share
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS session_look (
    chat     TEXT PRIMARY KEY, -- chat.id
    files    INTEGER NOT NULL, -- how many it had when its home last looked, shared ones too
    left_out INTEGER NOT NULL  -- how many of them did not come here whole
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS session_state (
    chat  TEXT PRIMARY KEY, -- chat.id
    state TEXT NOT NULL,    -- the file its harness goes on from, where that is not the transcript
    said  INTEGER           -- row.n of the last message in it, as far as it came here
) WITHOUT ROWID;";

/// Whose files: a chat's own, or those in the folder it shares with its project's others.
#[derive(Clone, Copy, Debug)]
pub struct Owner<'a> {
    pub chat: &'a str,
    pub folder: Option<&'a str>,
}

impl<'a, T: AsRef<str> + ?Sized> From<&'a T> for Owner<'a> {
    fn from(chat: &'a T) -> Self {
        let (chat, folder) = (chat.as_ref(), None);
        Self { chat, folder }
    }
}

impl Owner<'_> {
    /// What `session.chat` says of its files; none of a folder the chat does not name.
    pub(crate) fn key(&self, log: &Log) -> Result<Option<String>> {
        chat_no(&log.db, self.chat)?;
        let Some(folder) = self.folder else {
            return Ok(Some(self.chat.to_owned()));
        };
        let named =
            "SELECT 'folder:' || folder FROM session_folder WHERE chat = ?1 AND folder = ?2";
        let mut named = log.db.prepare_cached(named)?;
        Ok(named
            .query_row([self.chat, folder], |row| row.get(0))
            .optional()?)
    }
}

/// What `session.chat` says of the version that is to take the place of file `no`.
fn next(no: i64) -> String {
    format!("next:{no}")
}

/// A file, or the next version of one, as its row says.
#[derive(Clone, Copy)]
struct Known {
    no: i64,
    size: i64,
    packed: i64,
    whole: bool,
}

fn known(log: &Log, key: &str, name: &str) -> Result<Option<Known>> {
    let known = "SELECT no, size, packed, modified IS NOT NULL FROM session
         WHERE chat = ?1 AND name = ?2";
    let mut known = log.db.prepare_cached(known)?;
    let known = known.query_row([key, name], |row| {
        Ok(Known {
            no: row.get(0)?,
            size: row.get(1)?,
            packed: row.get(2)?,
            whole: row.get(3)?,
        })
    });
    Ok(known.optional()?)
}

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
    /// Has `chat` name the folder it shares with its project's others, and no other.
    pub fn share_folder(&mut self, chat: &str, folder: &str) -> Result<()> {
        let log = self.log();
        chat_no(&log.db, chat)?;
        let known = "SELECT 1 FROM session_folder WHERE chat = ?1 AND folder = ?2";
        if !log.db.prepare_cached(known)?.exists([chat, folder])? {
            log.db.execute(
                "INSERT INTO session_folder (chat, folder) VALUES (?1, ?2)
                 ON CONFLICT (chat) DO UPDATE SET folder = excluded.folder",
                [chat, folder],
            )?;
        }
        Ok(())
    }

    /// Removes the files of a folder that are not among `names`.
    pub fn keep_shared(&mut self, chat: &str, folder: &str, names: &[String]) -> Result<()> {
        let owner = Owner {
            chat,
            folder: Some(folder),
        };
        let log = self.log_mut();
        let Some(key) = owner.key(log)? else {
            return Err(Error::NotNext);
        };
        let gone: Vec<i64> = {
            let mut all = (log.db).prepare("SELECT no, name FROM session WHERE chat = ?1")?;
            let all = all.query_map([key], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let all: Vec<(i64, String)> = all.collect::<rusqlite::Result<_>>()?;
            let gone = all.into_iter().filter(|(_, name)| !names.contains(name));
            gone.map(|(no, _)| no).collect()
        };
        for no in gone {
            let coming = "SELECT no FROM session WHERE chat = ?1";
            let coming = log.db.query_row(coming, [next(no)], |row| row.get(0));
            for no in [Some(no), coming.optional()?].into_iter().flatten() {
                cut(log, no, 0, None)?;
                log.db.execute("DELETE FROM session WHERE no = ?1", [no])?;
                // One left behind goes at the next opening.
                let _ = fs::remove_file(self::folder(log).join(no.to_string()));
            }
        }
        Ok(())
    }

    /// The files of `owner` that are here.
    pub fn session_files<'a>(&self, owner: impl Into<Owner<'a>>) -> Result<Vec<SessionCopy>> {
        self.files(
            owner.into(),
            "SELECT name, size, modified FROM session WHERE chat = ?1 ORDER BY name",
        )
    }

    /// The same as their home sent them last: of one with a newer version still to come that one.
    pub fn sent_files<'a>(&self, owner: impl Into<Owner<'a>>) -> Result<Vec<SessionCopy>> {
        self.files(
            owner.into(),
            "SELECT here.name, coalesce(next.size, here.size),
                    CASE WHEN next.no IS NULL THEN here.modified END
             FROM session AS here LEFT JOIN session AS next
             ON next.chat = 'next:' || here.no AND next.name = here.name
             WHERE here.chat = ?1 ORDER BY here.name",
        )
    }

    fn files(&self, owner: Owner, files: &str) -> Result<Vec<SessionCopy>> {
        let log = self.log();
        let Some(key) = owner.key(log)? else {
            return Ok(Vec::new());
        };
        let mut files = log.db.prepare_cached(files)?;
        let files = files.query_map([key], |row| {
            Ok(SessionCopy {
                name: row.get(0)?,
                size: row.get::<_, i64>(1)?.cast_unsigned(),
                modified: row.get(2)?,
            })
        })?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }

    /// The pieces of a file, in order; none of one that is not here.
    pub fn session_pieces<'a>(
        &self,
        owner: impl Into<Owner<'a>>,
        name: &str,
    ) -> Result<Vec<Piece>> {
        self.pieces(owner.into(), name, false)
    }

    /// The same of what [`Self::sent_files`] says.
    pub fn sent_pieces<'a>(&self, owner: impl Into<Owner<'a>>, name: &str) -> Result<Vec<Piece>> {
        self.pieces(owner.into(), name, true)
    }

    fn pieces(&self, owner: Owner, name: &str, sent: bool) -> Result<Vec<Piece>> {
        let log = self.log();
        let Some(key) = owner.key(log)? else {
            return Ok(Vec::new());
        };
        let Some(here) = known(log, &key, name)? else {
            return Ok(Vec::new());
        };
        let coming = match sent {
            true => known(log, &next(here.no), name)?,
            false => None,
        };
        let mut pieces = log.db.prepare_cached(
            "SELECT size, hash FROM session_piece WHERE session = ?1 ORDER BY start",
        )?;
        let pieces = pieces.query_map([coming.unwrap_or(here).no], |row| {
            Ok(Piece {
                size: row.get::<_, i64>(0)?.cast_unsigned(),
                hash: row.get(1)?,
            })
        })?;
        Ok(pieces.collect::<rusqlite::Result<_>>()?)
    }

    /// Puts `piece` at `from` in a file of `owner` as its home sent it last, which ends there from
    /// now on: what was after it goes. With `modified` that was the last; until then a file that
    /// was whole and did not only grow stays as it was. A place that is no piece's end, or a piece that is
    /// not what its hash says, is [`Error::NotNext`]; with too little room no piece is taken. A
    /// packed file that is not all there is [`Error::Damaged`], until [`check`] at the next open.
    pub fn put_session<'a>(
        &mut self,
        owner: impl Into<Owner<'a>>,
        name: &str,
        from: u64,
        piece: Option<&NewPiece>,
        modified: Option<i64>,
    ) -> Result<()> {
        let log = self.log_mut();
        let key = owner.into().key(log)?.ok_or(Error::NotNext)?;
        let from = i64::try_from(from).map_err(|_| Error::NotNext)?;
        let here = known(log, &key, name)?;
        let coming = match here {
            Some(here) => known(log, &next(here.no), name)?,
            None => None,
        };
        let sent = coming.or(here);
        let bytes = match piece {
            Some(piece) => {
                log.disk.accepts_files()?;
                let bytes = holds(piece.packed, piece.hash);
                Some(bytes.ok_or(Error::NotNext)?.len() as i64)
            }
            None => None,
        };
        if let Some(sent) = sent
            && from > 0
            && stored(log, sent.no)? < sent.packed
        {
            return Err(Error::Damaged);
        }
        let (no, mut packed) = match sent {
            Some(sent) if sent.size == from => {
                // Its home saw it change: that it is whole as it was stays true.
                if sent.whole && piece.is_none() && modified.is_none() {
                    return Ok(());
                }
                (sent.no, sent.packed)
            }
            Some(sent) if from < sent.size => {
                if piece.is_none() && modified.is_some() && coming.is_none() {
                    return cut(log, sent.no, from, modified).map(drop);
                }
                match sent.whole {
                    true => begin_next(log, sent.no, name, from)?,
                    false => (sent.no, cut(log, sent.no, from, None)?),
                }
            }
            None if from == 0 => {
                log.db.execute(
                    "INSERT INTO session (chat, name, size, packed) VALUES (?1, ?2, 0, 0)",
                    [key.as_str(), name],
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
        // The version before it, whose place it takes now that it is whole.
        let before = here.filter(|here| here.no != no && modified.is_some());
        let write = |log: &mut Log| -> Result<()> {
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
            if let Some(before) = before {
                writing.execute("DELETE FROM session_piece WHERE session = ?1", [before.no])?;
                writing.execute("DELETE FROM session WHERE no = ?1", [before.no])?;
                writing.execute(
                    "UPDATE session SET chat = ?2 WHERE no = ?1",
                    params![no, key],
                )?;
            }
            writing
                .prepare_cached(
                    "UPDATE session SET size = ?2, packed = ?3, modified = ?4 WHERE no = ?1",
                )?
                .execute(params![no, size, packed, modified])?;
            Ok(writing.commit()?)
        };
        let Some(before) = before else {
            return write(log);
        };
        on_the_disk(log, write)?;
        // One left behind goes at the next opening.
        let _ = fs::remove_file(folder(log).join(before.no.to_string()));
        Ok(())
    }

    /// Writes a file out as its home had it. Bytes that are not what came are [`Error::Damaged`].
    pub fn read_session<'a>(
        &self,
        owner: impl Into<Owner<'a>>,
        name: &str,
        to: &mut impl io::Write,
    ) -> Result<()> {
        let log = self.log();
        let key = owner.into().key(log)?.ok_or(Error::NoRow)?;
        let no: Option<i64> = log
            .db
            .query_row(
                "SELECT no FROM session WHERE chat = ?1 AND name = ?2",
                [key.as_str(), name],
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

/// Has what `write` commits be on the disk when it is done, unlike all else of a copy: bytes it
/// speaks of no more go after it.
fn on_the_disk<T>(log: &mut Log, write: impl FnOnce(&mut Log) -> Result<T>) -> Result<T> {
    log.db.pragma_update(None, "synchronous", "FULL")?;
    let done = write(log);
    log.db.pragma_update(None, "synchronous", "NORMAL")?;
    done
}

/// Whether a piece of file `no` starts at `from`, or it is the file's start.
fn is_start(log: &Log, no: i64, from: i64) -> Result<bool> {
    let piece = "SELECT 1 FROM session_piece WHERE session = ?1 AND start = ?2";
    Ok(from == 0 || log.db.prepare_cached(piece)?.exists([no, from])?)
}

/// Begins the next version of file `no` with the pieces before `from`, which one ends at: its
/// number, and how long they are, packed.
fn begin_next(log: &mut Log, no: i64, name: &str, from: i64) -> Result<(i64, i64)> {
    if !is_start(log, no, from)? {
        return Err(Error::NotNext);
    }
    let packed: i64 = log.db.query_row(
        "SELECT coalesce(sum(packed), 0) FROM session_piece WHERE session = ?1 AND start < ?2",
        [no, from],
        |row| row.get(0),
    )?;
    log.disk.accepts_files_with(packed.cast_unsigned())?;
    let folder = folder(log);
    let writing = log.db.transaction()?;
    writing.execute(
        "INSERT INTO session (chat, name, size, packed) VALUES (?1, ?2, ?3, ?4)",
        params![next(no), name, from, packed],
    )?;
    let begun = writing.last_insert_rowid();
    writing.execute(
        "INSERT INTO session_piece (session, start, size, packed, hash)
         SELECT ?1, start, size, packed, hash FROM session_piece
         WHERE session = ?2 AND start < ?3",
        [begun, no, from],
    )?;
    if packed > 0 {
        let path = folder.join(begun.to_string());
        let copied = (|| -> io::Result<()> {
            let first = fs::File::open(folder.join(no.to_string()))?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            io::copy(&mut first.take(packed.cast_unsigned()), &mut file)?;
            file.sync_data()?;
            fs::File::open(&folder)?.sync_all()
        })();
        if let Err(error) = copied {
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
    }
    writing.commit()?;
    Ok((begun, packed))
}

/// Leaves the pieces before `from`, which one ends at; how long they are, packed. Later pieces go
/// over what is cut off, so that it was cut is on the disk first. With `modified` that is all of it.
fn cut(log: &mut Log, no: i64, from: i64, modified: Option<i64>) -> Result<i64> {
    if !is_start(log, no, from)? {
        return Err(Error::NotNext);
    }
    let packed = on_the_disk(log, |log| {
        let writing = log.db.transaction()?;
        writing.execute(
            "DELETE FROM session_piece WHERE session = ?1 AND start >= ?2",
            [no, from],
        )?;
        let packed: i64 = writing.query_row(
            "SELECT coalesce(sum(packed), 0) FROM session_piece WHERE session = ?1",
            [no],
            |row| row.get(0),
        )?;
        writing.execute(
            "UPDATE session SET size = ?2, packed = ?3, modified = ?4 WHERE no = ?1",
            params![no, from, packed, modified],
        )?;
        writing.commit()?;
        Ok(packed)
    })?;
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
        cut(log, no, from, None)?;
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

pub(crate) fn folder(log: &Log) -> PathBuf {
    let folder: &Path = &log.files;
    folder.with_file_name("sessions")
}

/// Removes the files of chats that are here no more, and of folders none names any more; with a
/// file its next version.
pub(crate) fn sweep(log: &Log) -> Result<()> {
    log.db.execute_batch(
        "DELETE FROM session_folder WHERE chat NOT IN (SELECT id FROM chat);
         DELETE FROM session_look WHERE chat NOT IN (SELECT id FROM chat);
         DELETE FROM session_state WHERE chat NOT IN (SELECT id FROM chat);",
    )?;
    let gone = log.db.execute(
        "DELETE FROM session WHERE chat NOT IN (SELECT id FROM chat)
         AND chat NOT IN (SELECT 'folder:' || folder FROM session_folder)
         AND chat NOT LIKE 'next:%'",
        [],
    )?;
    let next = log.db.execute(
        "DELETE FROM session WHERE chat LIKE 'next:%'
         AND chat NOT IN (SELECT 'next:' || no FROM session)",
        [],
    )?;
    if gone + next > 0 {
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
