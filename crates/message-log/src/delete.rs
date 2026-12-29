//! Deleting for good: a chat, or what one row said. Nothing of the words stays in the database, in
//! its write-ahead log, or beside it, and the room goes back to the disk.

use crate::{
    Log, chat_no, is_gone, next_rev,
    types::*,
    write::{by_key, place},
};
use rusqlite::{Connection, OptionalExtension};
use std::{collections::HashSet, fs, io};

/// How much is removed at once. Every page wiped or moved passes through the write-ahead log, which
/// has only the room set aside to grow into on a full disk.
const ROWS: i64 = 1000;
const BYTES: i64 = 2_000_000;
const PAGES: i64 = 500;
/// What a copy's file ends in while only its beginning is here.
pub(crate) const PART: &str = ".part";

impl Log {
    /// Deletes `chat`; only its id and its conversation's stay, as deleted, also of one this log
    /// never had. On a full
    /// disk it uses the room set aside. Cut short, the rest goes at the next open.
    pub fn delete_chat(&mut self, chat: &str) -> Result<()> {
        self.with_room(|log| {
            log.mark_gone(chat)?;
            log.finish_deletes()
        })
    }

    /// Deletes every chat with this conversation of `harness`. One the log has no chat of is noted
    /// as deleted all the same, and anew each time: a copy elsewhere may have it, begun after it
    /// was deleted here before.
    pub fn delete_conversation(&mut self, harness: &str, conversation: &str) -> Result<()> {
        self.with_room(|log| {
            let chats = log.chats_of(harness, conversation)?;
            for chat in &chats {
                log.mark_gone(chat)?;
            }
            if chats.is_empty() {
                let writing = log.begin()?;
                let rev = next_rev(&writing)?;
                hide(&writing, &never_had(rev, harness, conversation))?;
                writing.commit()?;
            }
            log.finish_deletes()
        })
    }

    pub(crate) fn chats_of(&self, harness: &str, conversation: &str) -> Result<Vec<String>> {
        let mut chats = self
            .db
            .prepare_cached("SELECT id FROM chat WHERE harness = ?1 AND conversation = ?2")?;
        let chats = chats.query_map([harness, conversation], |row| row.get(0))?;
        Ok(chats.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes what a row said and shows, leaving it empty in its place. A message that has no place
    /// yet is cancelled first.
    pub fn erase(&mut self, chat: &str, key: i64) -> Result<Row> {
        self.with_room(|log| {
            let no = chat_no(&log.db, chat)?;
            let row = by_key(&log.db, no, key)?;
            if let (None, Some(state)) = (row.n, row.state) {
                return Err(Error::Settled(state));
            }
            if !row.erased {
                let writing = log.begin()?;
                let rev = next_rev(&writing)?;
                writing.execute(
                    "UPDATE row SET erased = 1, text = '', data = NULL, why = NULL, rev = ?3
                     WHERE chat = ?1 AND key = ?2",
                    (no, key, rev),
                )?;
                writing.execute(
                    "DELETE FROM row_file WHERE chat = ?1 AND key = ?2",
                    (no, key),
                )?;
                writing.commit()?;
            }
            log.tidy()?;
            by_key(&log.db, no, key)
        })
    }

    /// Ends a message that shows nowhere, at `at_ms`: its row stays, empty and in its place, so that
    /// its request is known.
    pub fn remove(&mut self, chat: &str, key: i64, at_ms: i64) -> Result<()> {
        self.with_room(|log| {
            let no = chat_no(&log.db, chat)?;
            let row = by_key(&log.db, no, key)?;
            let writing = log.begin()?;
            let n = place(&writing, no, row.n, State::Cancelled)?;
            let rev = next_rev(&writing)?;
            writing.execute(
                "UPDATE row SET state = 'cancelled', erased = 1, text = '', data = NULL, why = NULL,
                     at_ms = max(at_ms, ?5), n = ?4, rev = ?3
                 WHERE chat = ?1 AND key = ?2",
                (no, key, rev, n, at_ms),
            )?;
            writing.commit()?;
            log.tidy()
        })
    }

    /// Removes the files a new database found here that no row came to name: for once the session
    /// files were read back in.
    pub fn drop_found_files(&mut self) -> Result<()> {
        if self.db.execute("DELETE FROM found_file", [])? > 0 {
            self.tidy()?;
        }
        Ok(())
    }

    /// Runs a delete, once more with the room set aside if the disk is full.
    pub(crate) fn with_room<T>(&mut self, delete: impl Fn(&mut Self) -> Result<T>) -> Result<T> {
        let done = match delete(self) {
            Err(error) if error.may_be_full() => {
                self.disk.give_up_room()?;
                delete(self)
            }
            done => done,
        };
        self.disk.set_room_aside();
        done
    }

    pub(crate) fn mark_gone(&mut self, chat: &str) -> Result<()> {
        if is_gone(&self.db, chat)? {
            return Ok(());
        }
        let writing = self.begin()?;
        let gone = Gone {
            rev: next_rev(&writing)?,
            chat: chat.to_owned(),
            harness: None,
            conversation: None,
        };
        hide(&writing, &gone)?;
        Ok(writing.commit()?)
    }

    /// Removes the rows of every deleted chat, and what they leave behind.
    pub(crate) fn finish_deletes(&mut self) -> Result<()> {
        let left: Vec<i64> = self
            .db
            .prepare("SELECT left FROM gone WHERE left IS NOT NULL")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for no in left {
            while self.remove_some(no)? {}
            let writing = self.begin()?;
            writing.execute("DELETE FROM row_file WHERE chat = ?1", [no])?;
            writing.execute("DELETE FROM session_file WHERE chat = ?1", [no])?;
            writing.execute("UPDATE gone SET left = NULL WHERE left = ?1", [no])?;
            writing.commit()?;
        }
        self.tidy()
    }

    /// Removes the next rows of a deleted chat, and says whether there were any.
    fn remove_some(&self, no: i64) -> Result<bool> {
        let mut next = self.db.prepare_cached(
            "SELECT key, octet_length(text) + coalesce(octet_length(data), 0) FROM row
             WHERE chat = ?1 ORDER BY key LIMIT ?2",
        )?;
        let mut next = next.query((no, ROWS))?;
        let (mut last, mut bytes) = (None, 0);
        while bytes < BYTES
            && let Some(row) = next.next()?
        {
            last = Some(row.get::<_, i64>(0)?);
            bytes += row.get::<_, i64>(1)?;
        }
        drop(next);
        let Some(last) = last else {
            return Ok(false);
        };
        self.db
            .prepare_cached("DELETE FROM row WHERE chat = ?1 AND key <= ?2")?
            .execute((no, last))?;
        Ok(true)
    }

    /// Removes files no row names, gives free pages back, and empties the write-ahead log, which
    /// still holds what was deleted.
    fn tidy(&mut self) -> Result<()> {
        self.db.execute(
            "DELETE FROM file WHERE NOT EXISTS (SELECT 1 FROM row_file WHERE hash = file.hash)",
            [],
        )?;
        let named: HashSet<String> = self
            .db
            .prepare("SELECT hash FROM file UNION ALL SELECT hash FROM found_file")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for file in fs::read_dir(&self.files)? {
            let file = file?;
            let kept = (file.file_name().to_str())
                .is_some_and(|name| named.contains(name.strip_suffix(PART).unwrap_or(name)));
            if !kept {
                match fs::remove_file(file.path()) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
        }
        let free = |log: &Self| -> Result<i64> {
            let count = "PRAGMA freelist_count";
            Ok(log.db.query_row(count, [], |row| row.get(0))?)
        };
        let mut left = free(self)?;
        while left > 0 {
            // It frees a page a step, so it is stepped to its end.
            let mut vacuum = self
                .db
                .prepare(&format!("PRAGMA incremental_vacuum({PAGES})"))?;
            let mut steps = vacuum.raw_query();
            while steps.next()?.is_some() {}
            let now = free(self)?;
            if now >= left {
                break;
            }
            left = now;
        }
        let busy: bool = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy { Err(Error::InUse) } else { Ok(()) }
    }
}

/// Takes a chat out of sight and notes it as deleted: its rows are left for
/// [`Log::finish_deletes`]. By what the chat says of itself, else by what `gone` does.
pub(crate) fn hide(db: &Connection, gone: &Gone) -> Result<()> {
    let known: Option<(i64, Option<String>, Option<String>)> = db
        .prepare_cached("DELETE FROM chat WHERE id = ?1 RETURNING no, harness, conversation")?
        .query_row([&gone.chat], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    let (no, harness, conversation) = match known {
        Some((no, harness, conversation)) => (Some(no), harness, conversation),
        None => (None, gone.harness.clone(), gone.conversation.clone()),
    };
    db.prepare_cached(
        "INSERT INTO gone (id, rev, harness, conversation, left) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET rev = max(rev, ?2)",
    )?
    .execute((&gone.chat, gone.rev, harness, conversation, no))?;
    Ok(())
}

/// Stands for the deleted chat of a conversation the log had none of.
pub(crate) fn never_had(rev: i64, harness: &str, conversation: &str) -> Gone {
    Gone {
        rev,
        chat: format!("{harness}:{conversation}"),
        harness: Some(harness.to_owned()),
        conversation: Some(conversation.to_owned()),
    }
}
