//! How whole a conversation is in its copy, and its files handed on as they are stored: packed, a
//! few pieces at a time, which whoever takes them checks by their hashes.

use crate::{Copied, Log, chat_no, sessions::*, types::*};
use flate2::bufread::GzDecoder;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::Read as _,
    os::unix::fs::FileExt,
};

/// How many of the newest messages and replies are looked for in the transcript, and in how much of
/// its end.
const NEWEST: usize = 200;
const END: usize = 8 * 1024 * 1024;
/// A shorter name of a record may stand in a transcript by chance.
const SHORTEST: usize = 8;

/// A conversation as its copy has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whole {
    /// Its own; each whole that says when it was `modified`.
    pub files: Vec<SessionCopy>,
    /// What it shares with its project's others, and where its home has that.
    pub folder: Option<String>,
    pub shared: Vec<SessionCopy>,
    /// The numbers of the messages and replies the log has after the last one that is in the
    /// transcript, the oldest first. None where that cannot be told.
    pub missing: Option<Vec<i64>>,
}

/// Pieces of a file that follow each other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub pieces: Vec<Piece>,
    /// All of them, packed.
    pub packed: Vec<u8>,
}

impl Part {
    /// What the pieces hold; none when any is not what its hash says.
    pub fn unpack(&self) -> Option<Vec<u8>> {
        let mut packed = self.packed.as_slice();
        let mut all = Vec::new();
        for piece in &self.pieces {
            let size = usize::try_from(piece.size)
                .ok()
                .filter(|size| *size <= PIECE)?;
            let from = all.len();
            GzDecoder::new(&mut packed)
                .take(PIECE as u64 + 1)
                .read_to_end(&mut all)
                .ok()?;
            if all.len() - from != size || hash(&all[from..]) != piece.hash {
                return None;
            }
        }
        packed.is_empty().then_some(all)
    }
}

impl Copied {
    pub fn whole(&self, chat: &str) -> Result<Whole> {
        let log = self.log();
        let of = chat_no(&log.db, chat).and_then(|_| log.chat(chat))?;
        let folder: Option<String> = (log.db)
            .query_row(
                "SELECT folder FROM session_folder WHERE chat = ?1",
                [chat],
                |row| row.get(0),
            )
            .optional()?;
        let files = self.session_files(chat)?;
        let shared = match folder.as_deref() {
            Some(folder) => self.session_files(Owner {
                chat,
                folder: Some(folder),
            })?,
            None => Vec::new(),
        };
        let conversation = of.conversation.unwrap_or_default();
        let transcript = files.iter().find(|file| {
            let stem = std::path::Path::new(&file.name).file_stem();
            !conversation.is_empty()
                && stem.is_some_and(|stem| stem.to_string_lossy().ends_with(&conversation))
        });
        let missing = match transcript {
            Some(transcript) => self.missing(chat, &transcript.name)?,
            None => None,
        };
        Ok(Whole {
            files,
            folder,
            shared,
            missing,
        })
    }

    fn missing(&self, chat: &str, transcript: &str) -> Result<Option<Vec<i64>>> {
        let said = self.log().said(chat, None, NEWEST)?;
        let mut said: Vec<(i64, String)> = (said.into_iter())
            .filter(|row| !matches!(row.state, Some(State::Cancelled | State::Refused)))
            .filter_map(|row| Some((row.n?, row.source?.id)))
            .collect();
        if said.iter().any(|(_, id)| id.len() < SHORTEST) {
            return Ok(None);
        }
        if said.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let lengths: BTreeSet<usize> = said.iter().map(|(_, id)| id.len()).collect();
        // With its quotes.
        let longest = lengths.last().map_or(0, |longest| longest + 2);
        let Some((no, _)) = stored_as(self.log(), chat.into(), transcript)? else {
            return Ok(None);
        };
        // From its end back: most often the last piece has the last reply.
        let mut pieces: Vec<Stored> = pieces(self.log(), no)?;
        let mut looked = 0;
        let mut after = Vec::new();
        while let Some(piece) = pieces.pop().filter(|_| looked < END) {
            let part = Part {
                packed: read(self.log(), no, piece.at, piece.packed)?,
                pieces: vec![piece.piece],
            };
            let mut bytes = part.unpack().ok_or(Error::Damaged)?;
            looked += bytes.len();
            let start = bytes[..bytes.len().min(longest)].to_vec();
            bytes.extend(&after);
            let quoted = quoted(&bytes, &lengths);
            if let Some(found) = (said.iter()).position(|(_, id)| quoted.contains(id.as_bytes())) {
                said.truncate(found);
                return Ok(Some(said.into_iter().rev().map(|(n, _)| n).collect()));
            }
            after = start;
        }
        Ok(None)
    }

    /// The pieces of a file from `from` on, packed no more than `most` bytes, but one at least; none
    /// at its end. A place that is no piece's start is [`Error::NotNext`].
    pub fn session_part<'a>(
        &self,
        owner: impl Into<Owner<'a>>,
        name: &str,
        from: u64,
        most: usize,
    ) -> Result<Part> {
        let log = self.log();
        let Some((no, size)) = stored_as(log, owner.into(), name)? else {
            return Err(Error::NoRow);
        };
        if from == size {
            return Ok(Part::default());
        }
        let mut part = Vec::new();
        let (mut at, mut start, mut len) = (None, 0, 0);
        for piece in pieces(log, no)? {
            if start == from {
                at = Some(piece.at);
            }
            start += piece.piece.size;
            if at.is_none() {
                continue;
            }
            if len > 0 && len + piece.packed > most {
                break;
            }
            len += piece.packed;
            part.push(piece.piece);
        }
        let packed = read(log, no, at.ok_or(Error::NotNext)?, len)?;
        Ok(Part {
            pieces: part,
            packed,
        })
    }
}

/// Where a piece lies in its packed file.
struct Stored {
    piece: Piece,
    at: u64,
    packed: usize,
}

fn stored_as(log: &Log, owner: Owner, name: &str) -> Result<Option<(i64, u64)>> {
    let Some(key) = owner.key(log)? else {
        return Ok(None);
    };
    let mut known =
        (log.db).prepare_cached("SELECT no, size FROM session WHERE chat = ?1 AND name = ?2")?;
    let known = known.query_row([key.as_str(), name], |row| {
        Ok((row.get(0)?, row.get::<_, i64>(1)?.cast_unsigned()))
    });
    Ok(known.optional()?)
}

fn pieces(log: &Log, no: i64) -> Result<Vec<Stored>> {
    let mut pieces = log.db.prepare_cached(
        "SELECT size, packed, hash FROM session_piece WHERE session = ?1 ORDER BY start",
    )?;
    let mut at = 0;
    let pieces = pieces.query_map(params![no], |row| {
        let packed = row.get::<_, i64>(1)?.cast_unsigned();
        let piece = Piece {
            size: row.get::<_, i64>(0)?.cast_unsigned(),
            hash: row.get(2)?,
        };
        let stored = Stored {
            piece,
            at,
            packed: packed as usize,
        };
        at += packed;
        Ok(stored)
    })?;
    Ok(pieces.collect::<rusqlite::Result<_>>()?)
}

fn read(log: &Log, no: i64, at: u64, len: usize) -> Result<Vec<u8>> {
    let mut packed = vec![0; len];
    fs::File::open(folder(log).join(no.to_string()))?.read_exact_at(&mut packed, at)?;
    Ok(packed)
}

/// What stands in quotes in `bytes` and has one of these lengths.
fn quoted<'a>(bytes: &'a [u8], lengths: &BTreeSet<usize>) -> HashSet<&'a [u8]> {
    let quotes = (1..=bytes.len()).filter(|at| bytes[at - 1] == b'"');
    let ends = |from: usize, length: usize| {
        let end = bytes.get(from + length);
        (end == Some(&b'"')).then(|| &bytes[from..from + length])
    };
    quotes
        .flat_map(|from| lengths.iter().filter_map(move |length| ends(from, *length)))
        .collect()
}
