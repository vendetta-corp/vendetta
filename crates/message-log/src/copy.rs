//! Another computer's log, copied: its rows as they are there, and how far they were copied, saved
//! together. Its home alone writes it, batch after batch; here chats are only dropped.
//!
//! When the home's log is not the one copied before (a new disk, an older backup put back), a new
//! copy is begun beside the earlier ones, which may hold what the home has no more. A deleted chat
//! goes from all of them, and is remembered in the newest.

use crate::{
    Log, Room,
    delete::{PART, hide, never_had},
    is_gone, sessions,
    types::*,
    write::write_chat,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// What a copy keeps besides the log's own tables: where it stands, none in a new one, and the
/// change number, below 0, of the last deletion here that its home has heard of.
const COPIED: &str = "CREATE TABLE IF NOT EXISTS copied (
    epoch TEXT NOT NULL,
    rev   INTEGER NOT NULL,
    seen  INTEGER NOT NULL,
    -- The openings before it, as JSON. A coordinator set back to a version that had none names none.
    past  TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS told (rev INTEGER NOT NULL);
INSERT INTO told SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM told);";
/// The copy's place is saved with its rows, so what a power cut takes back is copied again: it
/// need not wait for the disk at each batch. And it is one of many, on a small computer.
const SMALL: &str = "PRAGMA synchronous = NORMAL; PRAGMA cache_size = -1024;";
/// The chats deleted here that its home has not heard of.
pub(crate) const NOT_HEARD: &str = "rev < (SELECT rev FROM told) ORDER BY rev DESC";
/// The most files asked for at once, and the most deleted chats told their home at once.
const WANTS: usize = 16;
const UNSAID: i64 = 1000;

/// A file still to come, and how much of it is here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    pub hash: String,
    pub have: u64,
}

/// What a copy says to its home: from where to go on, and what else to do.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Stands {
    /// None in a copy that has nothing yet.
    pub at: Option<Position>,
    pub wants: Vec<Want>,
    /// The next chats deleted here that their home has not heard of: it deletes them.
    pub gone: Vec<Gone>,
    /// Too little room for rows and files. Deletions are still taken.
    pub full: bool,
}

pub struct Copied {
    pub(crate) now: Log,
    /// The folder of all copies, each in one named by its number.
    folder: PathBuf,
    no: u32,
    room: Room,
    /// Files that rows name and whose bytes are not here, by size.
    missing: BTreeMap<String, u64>,
    /// Session files that were not all there when it was opened.
    pub short: usize,
}

impl Copied {
    /// Opens the newest copy in `folder`, or makes the first. A damaged one is left as it is, and
    /// the next begun.
    pub fn open(folder: &Path, room: Room) -> Result<Self> {
        let no = numbers(folder)?.last().copied().unwrap_or(1);
        let copied = match Self::open_no(folder, no, room) {
            Err(Error::Damaged) => Self::open_no(folder, no + 1, room),
            opened => opened,
        }?;
        match copied.sweep_earlier() {
            // The next opening does it, and this one is still read and deleted from.
            Err(error) if error.may_be_full() => {}
            swept => swept?,
        }
        Ok(copied)
    }

    /// An earlier version that deleted a chat from the copies before this one left its session files.
    fn sweep_earlier(&self) -> Result<()> {
        for mut log in self.earlier()? {
            let named = "SELECT 1 FROM sqlite_master WHERE name = 'session'";
            if log.db.prepare(named)?.exists([])? {
                log.with_room(|log| {
                    log.db.execute_batch(sessions::TABLES)?;
                    sessions::sweep(log)
                })?;
            }
        }
        Ok(())
    }

    fn open_no(folder: &Path, no: u32, room: Room) -> Result<Self> {
        let mut now = Log::open(&folder.join(no.to_string()), room)?;
        now.db.execute_batch(COPIED)?;
        // A copy begun before places named the openings before them.
        let past = "SELECT 1 FROM pragma_table_info('copied') WHERE name = 'past'";
        if !now.db.prepare(past)?.exists([])? {
            let add = "ALTER TABLE copied ADD COLUMN past TEXT NOT NULL DEFAULT '[]'";
            now.db.execute_batch(add)?;
        }
        now.db.execute_batch(sessions::TABLES)?;
        now.db.execute_batch(SMALL)?;
        let short = sessions::check(&mut now)?;
        sessions::sweep(&now)?;
        let mut missing = BTreeMap::new();
        {
            let mut files = now.db.prepare("SELECT hash, size FROM file")?;
            let mut files = files.query([])?;
            while let Some(file) = files.next()? {
                let hash: String = file.get(0)?;
                if !now.files.join(&hash).exists() {
                    missing.insert(hash, file.get::<_, i64>(1)?.cast_unsigned());
                }
            }
        }
        Ok(Self {
            now,
            folder: folder.to_owned(),
            no,
            room,
            missing,
            short,
        })
    }

    /// What to answer its home.
    pub fn answer(&mut self) -> Result<Stands> {
        Ok(Stands {
            at: self.stands()?,
            wants: self.wants()?,
            gone: self.now.gone_where(NOT_HEARD, (UNSAID,))?,
            full: self.now.disk.accepts().is_err(),
        })
    }

    /// Its home has heard of the deletions here down to the change number `rev`.
    pub fn heard(&mut self, rev: i64) -> Result<()> {
        self.now
            .db
            .execute("UPDATE told SET rev = ?1 WHERE rev > ?1", [rev])?;
        Ok(())
    }

    /// The copy itself, to read.
    pub fn log(&self) -> &Log {
        &self.now
    }

    pub(crate) fn log_mut(&mut self) -> &mut Log {
        &mut self.now
    }

    /// The place in its home's changes up to which all is here.
    pub(crate) fn stands(&self) -> Result<Option<Position>> {
        let at = self
            .now
            .db
            .prepare_cached("SELECT epoch, rev, seen, past FROM copied")?
            .query_row([], |row| {
                let past: String = row.get(3)?;
                let at = Position {
                    epoch: row.get(0)?,
                    rev: row.get(1)?,
                    seen: row.get(2)?,
                    before: Vec::new(),
                };
                Ok((at, past))
            })
            .optional()?;
        let Some((at, past)) = at else {
            return Ok(None);
        };
        let before = serde_json::from_str(&past).map_err(|_| Error::Damaged)?;
        Ok(Some(Position { before, ..at }))
    }

    /// Takes the changes that follow on where it stands, all or none, but nothing of a chat that was
    /// deleted here. Others are [`Error::NotNext`], and with too little room it takes none.
    pub fn take(&mut self, changes: &Changes) -> Result<()> {
        // A computer set back to a version that names no openings before its place gives none back.
        let place =
            |at: &Option<Position>| at.as_ref().map(|at| (at.epoch.clone(), at.rev, at.seen));
        if place(&self.stands()?) != place(&changes.from) {
            return Err(Error::NotNext);
        }
        self.now.disk.accepts()?;
        let deleted: Vec<Gone> = changes
            .changes
            .iter()
            .filter_map(|change| match change {
                Change::Gone(gone) => Some(gone.clone()),
                _ => None,
            })
            .collect();
        self.drop_earlier(&deleted)?;
        let files = self.now.files.clone();
        let mut named = BTreeMap::new();
        let mut wipe = !deleted.is_empty();
        let writing = self.now.db.transaction()?;
        for (rev, chat) in &changes.chats {
            put(&writing, *rev, chat)?;
        }
        for change in &changes.changes {
            match change {
                Change::Chat { rev, chat } => put(&writing, *rev, chat)?,
                Change::Gone(gone) => drop_chat(&writing, gone, false)?,
                Change::Row(row) if is_gone(&writing, &row.chat)? => {}
                Change::Row(row) => {
                    wipe |= write_row(&writing, row)?;
                    for file in &row.files {
                        if !files.join(&file.hash).exists() {
                            named.insert(file.hash.clone(), file.size.cast_unsigned());
                        }
                    }
                }
            }
        }
        let to = &changes.to;
        let past = serde_json::to_string(&to.before).map_err(|_| Error::Damaged)?;
        writing.execute("DELETE FROM copied", [])?;
        writing.execute(
            "INSERT INTO copied (epoch, rev, seen, past) VALUES (?1, ?2, ?3, ?4)",
            (&to.epoch, to.rev, to.seen, past),
        )?;
        writing.execute("UPDATE log SET rev = ?1", [to.rev])?;
        writing.commit()?;
        self.missing.append(&mut named);
        if wipe {
            self.now.with_room(finish)?;
        }
        Ok(())
    }

    /// Drops chats their home deleted, ahead of the changes that say so and on a full disk too.
    pub fn delete(&mut self, gone: &[Gone]) -> Result<()> {
        self.drop_earlier(gone)?;
        drop_all(&mut self.now, gone, false)
    }

    /// Drops the chats of a conversation its home has no more, or whose home is gone for good.
    pub fn delete_conversation(&mut self, harness: &str, conversation: &str) -> Result<()> {
        self.delete(&[never_had(-1, harness, conversation)])
    }

    /// Whether it has a chat of this conversation, in a copy before this one too.
    pub fn holds(&self, harness: &str, conversation: &str) -> Result<bool> {
        if !self.now.chats_of(harness, conversation)?.is_empty() {
            return Ok(true);
        }
        for log in self.earlier()? {
            if !log.chats_of(harness, conversation)?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Begins a copy of another log of the same home. The ones before stay, and what was deleted
    /// stays so.
    pub fn begin_anew(&mut self) -> Result<()> {
        let making = self.folder.join("making");
        match fs::remove_dir_all(&making) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
        let new = Log::open(
            &making,
            Room {
                delete: 0,
                ..self.room
            },
        )?;
        {
            let mut gone = (self.now.db)
                .prepare("SELECT id, harness, conversation FROM gone ORDER BY abs(rev)")?;
            let mut gone = gone.query([])?;
            let writing = new.db.unchecked_transaction()?;
            let mut rev = 0;
            while let Some(row) = gone.next()? {
                rev -= 1;
                let gone = Gone {
                    rev,
                    chat: row.get(0)?,
                    harness: row.get(1)?,
                    conversation: row.get(2)?,
                };
                hide(&writing, &gone)?;
            }
            writing.commit()?;
        }
        drop(new);
        let no = self.no + 1;
        fs::rename(&making, self.folder.join(no.to_string()))?;
        fs::File::open(&self.folder)?.sync_all()?;
        *self = Self::open_no(&self.folder, no, self.room)?;
        Ok(())
    }

    /// Some of the files still to come.
    fn wants(&mut self) -> Result<Vec<Want>> {
        let mut wants = Vec::new();
        let mut over = Vec::new();
        for hash in self.missing.keys() {
            if wants.len() == WANTS {
                break;
            }
            let named = (self.now.db)
                .prepare_cached("SELECT 1 FROM row_file WHERE hash = ?1")?
                .exists([hash])?;
            if named {
                let have = fs::metadata(self.part(hash)).map_or(0, |part| part.len());
                wants.push(Want {
                    hash: hash.clone(),
                    have,
                });
            } else {
                over.push(hash.clone());
            }
        }
        for hash in over {
            self.missing.remove(&hash);
        }
        Ok(wants)
    }

    /// Adds the next `bytes` of a file it wants, or with none leaves off wanting it until the next
    /// open: its home has it no more. What is not next is passed over. A file whose bytes turn out
    /// to be others starts again.
    pub fn add_file(&mut self, hash: &str, offset: u64, bytes: Option<&[u8]>) -> Result<()> {
        let Some(size) = self.missing.get(hash).copied() else {
            return Ok(());
        };
        let path = self.part(hash);
        let Some(bytes) = bytes else {
            self.missing.remove(hash);
            let _ = fs::remove_file(path);
            return Ok(());
        };
        let have = fs::metadata(&path).map_or(0, |part| part.len());
        if have != offset {
            return Ok(());
        }
        self.now.disk.accepts()?;
        let mut part = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
        part.write_all(bytes)?;
        if have + (bytes.len() as u64) < size {
            return Ok(());
        }
        part.sync_all()?;
        if digest(&path)? == hash {
            fs::rename(&path, self.now.files.join(hash))?;
            self.missing.remove(hash);
        } else {
            fs::remove_file(&path)?;
        }
        Ok(())
    }

    fn part(&self, hash: &str) -> PathBuf {
        self.now.files.join(format!("{hash}{PART}"))
    }

    /// Drops chats from the copies before this one, by the conversation too: a home that lost its
    /// log gave them new ids. But a deletion such a copy knows already, told again by an older log
    /// put back, leaves the conversation's later chat, begun when its owner resumed it.
    fn drop_earlier(&self, gone: &[Gone]) -> Result<()> {
        if gone.is_empty() {
            return Ok(());
        }
        for mut log in self.earlier()? {
            // One made before session files has no tables of them, and deleting looks there.
            log.with_room(|log| Ok(log.db.execute_batch(sessions::TABLES)?))?;
            drop_all(&mut log, gone, true)?;
        }
        Ok(())
    }

    /// How many copies of logs its home had before are kept.
    pub fn lost(&self) -> Result<u32> {
        let earlier = numbers(&self.folder)?.into_iter();
        Ok(earlier.filter(|no| *no < self.no).count() as u32)
    }

    /// The copies before this one, the latest first: there is hardly ever one, so they are opened
    /// each time.
    pub(crate) fn earlier(&self) -> Result<Vec<Log>> {
        let room = Room {
            delete: 0,
            ..self.room
        };
        let mut earlier = Vec::new();
        for no in numbers(&self.folder)?.into_iter().rev() {
            if no >= self.no {
                continue;
            }
            match Log::open(&self.folder.join(no.to_string()), room) {
                Ok(log) => {
                    log.db.execute_batch(SMALL)?;
                    earlier.push(log);
                }
                // Nothing can be found in it any more.
                Err(Error::Damaged) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(earlier)
    }
}

/// The copies there are, oldest first.
fn numbers(folder: &Path) -> Result<Vec<u32>> {
    let folders = match fs::read_dir(folder) {
        Ok(folders) => folders,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    for folder in folders {
        found.extend((folder?.file_name().to_str()).and_then(|name| name.parse::<u32>().ok()));
    }
    found.sort_unstable();
    Ok(found)
}

fn drop_all(log: &mut Log, gone: &[Gone], earlier: bool) -> Result<()> {
    log.with_room(|log| {
        let writing = log.db.transaction()?;
        for gone in gone {
            let known = earlier
                && gone.rev > 0
                && writing
                    .prepare_cached("SELECT 1 FROM gone WHERE id = ?1 AND rev = ?2")?
                    .exists((&gone.chat, gone.rev))?;
            if !known {
                drop_chat(&writing, gone, earlier)?;
            }
        }
        writing.commit()?;
        finish(log)
    })
}

/// Removes what deleted chats leave behind.
fn finish(log: &mut Log) -> Result<()> {
    sessions::sweep(log)?;
    log.finish_deletes()
}

/// Drops the chat `gone` names, and with `by_conversation`, or when its home had no chat of the
/// conversation, every chat of that. What is dropped by this side's own word has a change number
/// below 0, until its home says it.
fn drop_chat(writing: &Transaction, gone: &Gone, by_conversation: bool) -> Result<()> {
    if let (Some(harness), Some(conversation)) = (&gone.harness, &gone.conversation)
        && (by_conversation || gone.chat == never_had(0, harness, conversation).chat)
    {
        let chats: Vec<String> = writing
            .prepare_cached("SELECT id FROM chat WHERE harness = ?1 AND conversation = ?2")?
            .query_map([harness, conversation], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for chat in chats {
            let gone = Gone {
                rev: below(writing)?,
                chat,
                ..gone.clone()
            };
            hide(writing, &gone)?;
        }
    }
    let rev = match gone.rev {
        // An earlier copy counts its own.
        rev if rev < 0 || by_conversation => below(writing)?,
        rev => rev,
    };
    hide(
        writing,
        &Gone {
            rev,
            ..gone.clone()
        },
    )
}

fn below(writing: &Transaction) -> Result<i64> {
    Ok(writing
        // Never one its home has heard of already.
        .prepare_cached("SELECT min(coalesce((SELECT min(rev) FROM gone), 0), rev) - 1 FROM told")?
        .query_row([], |row| row.get(0))?)
}

fn put(writing: &Transaction, rev: i64, chat: &Chat) -> Result<()> {
    if is_gone(writing, &chat.id)? {
        return Ok(());
    }
    write_chat(writing, rev, chat)
}

/// Writes a row as its home has it; whether what it said was erased by that.
fn write_row(writing: &Transaction, row: &Row) -> Result<bool> {
    let no = crate::chat_no(writing, &row.chat)?;
    let erased = row.erased
        && writing
            .prepare_cached("SELECT 1 FROM row WHERE chat = ?1 AND key = ?2 AND NOT erased")?
            .exists((no, row.key))?;
    // The row there moved too, and comes next (`Log::put_in_order`).
    writing
        .prepare_cached("UPDATE row SET n = NULL WHERE chat = ?1 AND n = ?2 AND key <> ?3")?
        .execute((no, row.n, row.key))?;
    writing
        .prepare_cached(
            "INSERT INTO row (chat, key, n, rev, kind, state, why, sender, at_ms, about, source,
                              part, request, erased, text, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT (chat, key) DO UPDATE SET n = ?3, rev = ?4, kind = ?5, state = ?6,
                 why = ?7, sender = ?8, at_ms = ?9, about = ?10, source = ?11, part = ?12,
                 request = ?13, erased = ?14, text = ?15, data = ?16",
        )?
        .execute(params![
            no,
            row.key,
            row.n,
            row.rev,
            row.kind.as_str(),
            row.state.map(State::as_str),
            row.why,
            row.sender,
            row.at_ms,
            row.about,
            row.source.as_ref().map(|source| &source.id),
            row.source.as_ref().map(|source| source.part),
            row.request,
            row.erased,
            row.text,
            row.data,
        ])?;
    writing
        .prepare_cached("DELETE FROM row_file WHERE chat = ?1 AND key = ?2")?
        .execute((no, row.key))?;
    for (place, file) in (0_i64..).zip(&row.files) {
        // It names a file here.
        if file.hash.len() != 64 || !file.hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::Damaged);
        }
        writing
            .prepare_cached("INSERT INTO file (hash, size) VALUES (?1, ?2) ON CONFLICT DO NOTHING")?
            .execute((&file.hash, file.size))?;
        writing
            .prepare_cached(
                "INSERT INTO row_file (chat, key, place, hash, type) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute((no, row.key, place, &file.hash, &file.media_type))?;
    }
    Ok(erased)
}

fn digest(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hasher)?;
    let mut hash = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(hash, "{byte:02x}");
    }
    Ok(hash)
}
