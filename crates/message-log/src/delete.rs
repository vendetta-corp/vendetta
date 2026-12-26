//! Deleting for good: a chat, or what one row said. Nothing of the words stays in the database, in
//! its write-ahead log, or beside it, and the room goes back to the disk.

use crate::{Log, chat_no, is_gone, next_rev, types::*, write::by_key};
use rusqlite::OptionalExtension;
use std::{collections::HashSet, fs, io};

/// Rows removed at once, so that a long chat never fills the write-ahead log.
const AT_ONCE: i64 = 1000;

impl Log {
    /// Deletes `chat`; only its id stays, as deleted, also of one this log never had. On a full
    /// disk it uses the room set aside. Cut short, the rest goes at the next open.
    pub fn delete_chat(&mut self, chat: &str) -> Result<()> {
        self.with_room(|log| {
            log.mark_gone(chat)?;
            log.finish_deletes()
        })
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

    /// Runs a delete, once more with the room set aside if the disk is full.
    fn with_room<T>(&mut self, delete: impl Fn(&mut Self) -> Result<T>) -> Result<T> {
        let done = match delete(self) {
            Err(Error::DiskFull) => {
                self.disk.give_up_room()?;
                delete(self)
            }
            done => done,
        };
        self.disk.set_room_aside();
        done
    }

    fn mark_gone(&mut self, chat: &str) -> Result<()> {
        if is_gone(&self.db, chat)? {
            return Ok(());
        }
        let writing = self.begin()?;
        let no: Option<i64> = writing
            .query_row(
                "DELETE FROM chat WHERE id = ?1 RETURNING no",
                [chat],
                |row| row.get(0),
            )
            .optional()?;
        let rev = next_rev(&writing)?;
        writing.execute(
            "INSERT INTO gone (id, rev, left) VALUES (?1, ?2, ?3)",
            (chat, rev, no),
        )?;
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
            while self.db.execute(
                "DELETE FROM row WHERE id IN (SELECT id FROM row WHERE chat = ?1 LIMIT ?2)",
                (no, AT_ONCE),
            )? > 0
            {}
            let writing = self.begin()?;
            writing.execute("DELETE FROM row_file WHERE chat = ?1", [no])?;
            writing.execute("DELETE FROM session_file WHERE chat = ?1", [no])?;
            writing.execute("UPDATE gone SET left = NULL WHERE left = ?1", [no])?;
            writing.commit()?;
        }
        self.tidy()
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
            .prepare("SELECT hash FROM file")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for file in fs::read_dir(&self.files)? {
            let file = file?;
            let kept = file
                .file_name()
                .to_str()
                .is_some_and(|name| named.contains(name));
            if !kept {
                match fs::remove_file(file.path()) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                        return Err(error.into());
                    }
                    _ => {}
                }
            }
        }
        // It frees a page a step, so it is stepped to its end.
        let mut vacuum = self.db.prepare("PRAGMA incremental_vacuum")?;
        let mut steps = vacuum.raw_query();
        while steps.next()?.is_some() {}
        drop(steps);
        let busy: bool = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy { Err(Error::InUse) } else { Ok(()) }
    }
}
