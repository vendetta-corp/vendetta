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
/// What a record's own id is the value of: other records may name it too, before it is there.
const OWN: [&[u8]; 2] = [b"\"uuid\":", b"\"id\":"];
/// The longest of them, a space, and the id's quotes.
const AROUND: usize = 10;

/// A conversation as its copy has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whole {
    /// Its own; each whole that says when it was `modified`.
    pub files: Vec<SessionCopy>,
    /// What it shares with its project's others, and where its home has that.
    pub folder: Option<String>,
    pub shared: Vec<SessionCopy>,
    /// The numbers of the messages and replies the log has after the last one that is in the
    /// transcript, the oldest first. None where that cannot be told. One that waits, or was given
    /// and not read yet, has no number and is never among them.
    pub missing: Option<Vec<i64>>,
    /// How many of its files, shared ones too, were not here whole when its home last looked at
    /// them. None where that home does not say.
    #[serde(default)]
    pub left_out: Option<u64>,
    /// The file its harness goes on from, as its home described it, where that is not the
    /// transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<serde_json::Value>,
}

/// What a chat goes on from, of a harness that doesn't go on from the transcript.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GoesOn {
    pub state: Option<serde_json::Value>,
    /// The number of the last message in it; none while not all of it is here.
    pub said: Option<i64>,
}

/// What can be said of a [`Whole`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Whole,
    /// So much is surely not here; whether that is `all` may not be known.
    Lacks {
        files: u64,
        messages: u64,
        all: bool,
    },
    /// Nothing is known to be missing, nor that nothing is.
    Unclear,
}

impl Whole {
    pub fn standing(&self) -> Standing {
        if self.is_whole() {
            return Standing::Whole;
        }
        let files = self.files.iter().chain(&self.shared);
        let unfinished = files.filter(|file| file.modified.is_none()).count() as u64;
        let files = self.left_out.unwrap_or(0).max(unfinished);
        let messages = self.missing.as_ref().map_or(0, Vec::len) as u64;
        if files + messages == 0 {
            return Standing::Unclear;
        }
        Standing::Lacks {
            files,
            messages,
            all: self.left_out.is_some() && self.missing.is_some(),
        }
    }

    /// Whether all its home had at the last look is here.
    pub fn is_whole(&self) -> bool {
        let mut files = self.files.iter().chain(&self.shared);
        files.all(|file| file.modified.is_some())
            && self.left_out == Some(0)
            && self.missing.as_ref().is_some_and(Vec::is_empty)
    }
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
    /// The chat it has of a conversation; the last one, should there be several.
    pub fn chat_of(&self, harness: &str, conversation: &str) -> Result<Option<String>> {
        Ok(self.log().chats_of(harness, conversation)?.pop())
    }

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
        let goes_on: Option<(String, Option<i64>)> = (log.db)
            .query_row(
                "SELECT state, said FROM session_state WHERE chat = ?1",
                [chat],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (state, last) = goes_on.unzip();
        let missing = match (transcript, last.flatten()) {
            // Its home knows what is in the file it goes on from.
            (_, Some(last)) => Some(self.after(chat, last)?),
            (Some(transcript), None) => self.missing(chat, &transcript.name)?,
            (None, None) => None,
        };
        let looked: Option<(i64, i64)> = (log.db)
            .query_row(
                "SELECT files, left_out FROM session_look WHERE chat = ?1",
                [chat],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        // Fewer are here than it said: some went since, as with a backup that was put back.
        let here = (files.len() + shared.len()) as i64;
        let left_out = looked.map(|(files, left_out)| left_out.max(files - here).cast_unsigned());
        Ok(Whole {
            files,
            folder,
            shared,
            missing,
            left_out,
            state: state.and_then(|state| serde_json::from_str(&state).ok()),
        })
    }

    /// The numbers of what was said after the row `last`, the oldest first.
    fn after(&self, chat: &str, last: i64) -> Result<Vec<i64>> {
        let said = self.log().said(chat, None, NEWEST)?.into_iter();
        let mut after: Vec<i64> = (said.filter(is_said).filter_map(|row| row.n))
            .take_while(|n| *n > last)
            .collect();
        after.reverse();
        Ok(after)
    }

    /// Its home looked at the files of `chat`, those it shares too: how many there are, and how
    /// many of them it could not bring here whole. What it goes on from, if not the transcript.
    pub fn looked(
        &mut self,
        chat: &str,
        files: u64,
        left_out: u64,
        goes_on: &GoesOn,
    ) -> Result<()> {
        let log = self.log();
        chat_no(&log.db, chat)?;
        let few = |count: u64| i64::try_from(count).unwrap_or(i64::MAX);
        log.db.execute(
            "INSERT OR REPLACE INTO session_look (chat, files, left_out) VALUES (?1, ?2, ?3)",
            params![chat, few(files), few(left_out)],
        )?;
        match &goes_on.state {
            Some(state) => log.db.execute(
                "INSERT INTO session_state (chat, state, said) VALUES (?1, ?2, ?3)
                 ON CONFLICT (chat) DO UPDATE
                 SET state = excluded.state, said = coalesce(excluded.said, said)",
                params![chat, state.to_string(), goes_on.said],
            )?,
            None => (log.db).execute("DELETE FROM session_state WHERE chat = ?1", [chat])?,
        };
        Ok(())
    }

    fn missing(&self, chat: &str, transcript: &str) -> Result<Option<Vec<i64>>> {
        let said = self.log().said(chat, None, NEWEST)?;
        // One without a source was handed over and never read back: it is not there.
        let said: Vec<(i64, Option<String>)> = (said.into_iter())
            .filter(is_said)
            .filter_map(|row| Some((row.n?, row.source.map(|source| source.id))))
            .collect();
        if said.is_empty() {
            return Ok(Some(Vec::new()));
        }
        // No transcript has it as it is, so that it can't be told to be there, or not to be.
        let unclear = |id: &str| id.len() < SHORTEST || is_made_up(id);
        let ids = said.iter().filter_map(|(_, id)| id.as_deref());
        let lengths: BTreeSet<usize> = (ids.filter(|id| !unclear(id)).map(str::len)).collect();
        let Some(longest) = lengths.last().map(|longest| longest + AROUND) else {
            return Ok(None);
        };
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
            bytes.extend(&after);
            let there = own_ids(&bytes, &lengths);
            let is_there =
                |id: &Option<String>| id.as_ref().is_some_and(|id| there.contains(id.as_bytes()));
            if let Some(found) = said.iter().position(|(_, id)| is_there(id)) {
                let after = &said[..found];
                let mut ids = after.iter().filter_map(|(_, id)| id.as_deref());
                let clear = !ids.any(unclear);
                return Ok(clear.then(|| after.iter().rev().map(|(n, _)| *n).collect()));
            }
            bytes.truncate(longest);
            after = bytes;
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

fn is_said(row: &Row) -> bool {
    !matches!(row.state, Some(State::Cancelled | State::Refused))
}

/// Whether a reader made this id up, by the place of a record that has none.
pub fn is_made_up(id: &str) -> bool {
    const PLACE: usize = "-line-0123456789abcdef-0123456789abcdef".len();
    let place = id.len().checked_sub(PLACE).and_then(|at| id.get(at..));
    place.is_some_and(|place| {
        let numbers = place
            .strip_prefix("-line-")
            .and_then(|at| at.split_once('-'));
        let number = |at: &str| at.len() == 16 && at.bytes().all(|byte| byte.is_ascii_hexdigit());
        numbers.is_some_and(|(at, hash)| number(at) && number(hash))
    })
}

/// The ids of the records in `bytes` that have one of these lengths.
fn own_ids<'a>(bytes: &'a [u8], lengths: &BTreeSet<usize>) -> HashSet<&'a [u8]> {
    let starts = (1..=bytes.len()).filter(|at| {
        let before = &bytes[..at - 1];
        let before = before.strip_suffix(b" ").unwrap_or(before);
        bytes[at - 1] == b'"' && OWN.iter().any(|own| before.ends_with(own))
    });
    let ends = |from: usize, length: usize| {
        let end = bytes.get(from + length);
        (end == Some(&b'"')).then(|| &bytes[from..from + length])
    };
    starts
        .flat_map(|from| lengths.iter().filter_map(move |length| ends(from, *length)))
        .collect()
}
