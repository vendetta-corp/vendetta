//! Reading the log: chats, a page of one, one row, and what changed after a position.

use crate::{Log, chat_no, types::*};
use rusqlite::{Connection, OptionalExtension, Params};
use std::{
    fs,
    io::{self, Read as _, Seek as _, SeekFrom},
};

const CHAT: &str = "SELECT id, home, term, harness, conversation, project, title, created_ms, \
                    read_n, muted, moved_from, rev FROM chat";

const ROW: &str = "SELECT chat.id, row.key, row.n, row.rev, row.kind, row.state, row.why, \
                   row.sender, row.at_ms, row.about, row.source, row.part, row.request, \
                   row.erased, row.text, row.data, row.chat FROM row JOIN chat ON chat.no = row.chat";

/// The earlier openings a position names.
const BEFORE: i64 = 16;

impl Log {
    pub fn chats(&self) -> Result<Vec<Chat>> {
        let found = chats(&self.db, "ORDER BY no", [])?;
        Ok(found.into_iter().map(|(_, chat)| chat).collect())
    }

    pub fn chat(&self, id: &str) -> Result<Chat> {
        chat_no(&self.db, id)?;
        let found = chats(&self.db, "WHERE id = ?1", [id])?.pop();
        found.map(|(_, chat)| chat).ok_or(Error::NoChat)
    }

    /// The chat of this conversation of `harness`, when it has one.
    pub fn chat_of(&self, harness: &str, conversation: &str) -> Result<Option<Chat>> {
        let which = "WHERE harness = ?1 AND conversation = ?2 ORDER BY no DESC LIMIT 1";
        let found = chats(&self.db, which, [harness, conversation])?.pop();
        Ok(found.map(|(_, chat)| chat))
    }

    /// The message accepted under `request`, in whichever chat.
    pub fn sent(&self, request: &str) -> Result<Option<Row>> {
        Ok(rows(&self.db, "WHERE row.request = ?1", [request])?.pop())
    }

    /// The messages accepted under a request, of every chat, whose fate is still open, in the order
    /// they came.
    pub fn unsettled(&self) -> Result<Vec<Row>> {
        rows(
            &self.db,
            "WHERE row.state IN ('waiting', 'given') AND row.request IS NOT NULL ORDER BY row.id",
            [],
        )
    }

    /// The messages with `words` in their data. It reads every row, so it is for what is rare.
    pub fn with_data(&self, words: &str) -> Result<Vec<Row>> {
        rows(
            &self.db,
            "WHERE row.request IS NOT NULL AND instr(row.data, ?1) > 0 ORDER BY row.id",
            [words],
        )
    }

    /// Those of one chat, with the ones nobody can say arrived, in the order they came.
    pub fn open_messages(&self, chat: &str) -> Result<Vec<Row>> {
        let mut found = rows(
            &self.db,
            "WHERE chat.id = ?1 AND row.state = 'may_have_arrived' AND NOT row.erased
                 AND row.request IS NOT NULL ORDER BY row.key",
            [chat],
        )?;
        found.extend(rows(
            &self.db,
            "WHERE row.state IN ('waiting', 'given') AND row.request IS NOT NULL
                 AND +chat.id = ?1 ORDER BY row.id",
            [chat],
        )?);
        Ok(found)
    }

    /// Whether a chat with this conversation of `harness` was deleted. Its session file may still be
    /// there: whoever reads old ones in leaves such a conversation out.
    pub fn was_deleted(&self, harness: &str, conversation: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached("SELECT 1 FROM gone WHERE conversation = ?1 AND harness = ?2")?
            .exists([conversation, harness])?)
    }

    /// Up to `limit` rows of `chat` before the number `before`, or its newest.
    pub fn page(&self, chat: &str, before: Option<i64>, limit: usize) -> Result<Page> {
        self.page_of(chat, before, limit, usize::MAX)
    }

    /// Such a page, and no more once its rows say `bytes`.
    pub(crate) fn page_of(
        &self,
        chat: &str,
        before: Option<i64>,
        limit: usize,
        bytes: usize,
    ) -> Result<Page> {
        let no = chat_no(&self.db, chat)?;
        let (mut found, cut) = rows_of(
            &self.db,
            "WHERE row.chat = ?1 AND row.n < ?2 ORDER BY row.n DESC LIMIT ?3",
            (no, before.unwrap_or(i64::MAX), one_more(limit)),
            bytes,
        )?;
        let more = cut || found.len() > limit;
        found.truncate(limit);
        found.reverse();
        let waiting = match before {
            Some(_) => Vec::new(),
            None => rows(
                &self.db,
                "WHERE row.chat = ?1 AND row.n IS NULL ORDER BY row.key",
                [no],
            )?,
        };
        Ok(Page {
            rows: found,
            waiting,
            more,
            at: self.position()?,
        })
    }

    /// Up to `limit` messages and replies of `chat` before the number `before`, the newest first.
    pub fn said(&self, chat: &str, before: Option<i64>, limit: usize) -> Result<Vec<Row>> {
        rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.n < ?2 AND row.kind IN ('message', 'reply')
                 AND NOT row.erased ORDER BY row.n DESC LIMIT ?3",
            (
                chat_no(&self.db, chat)?,
                before.unwrap_or(i64::MAX),
                i64::try_from(limit).unwrap_or(i64::MAX),
            ),
        )
    }

    /// The number of the last message or reply of `chat` that is in its harness's own files; 0
    /// before any is.
    pub fn last_written(&self, chat: &str) -> Result<i64> {
        let last = self.db.query_row(
            "SELECT n FROM row WHERE chat = ?1 AND n IS NOT NULL AND source IS NOT NULL
                 AND kind IN ('message', 'reply') ORDER BY n DESC LIMIT 1",
            [chat_no(&self.db, chat)?],
            |row| row.get(0),
        );
        Ok(last.optional()?.unwrap_or(0))
    }

    /// The row `key` of `chat`.
    pub fn row(&self, chat: &str, key: i64) -> Result<Option<Row>> {
        let no = chat_no(&self.db, chat)?;
        let found = rows(&self.db, "WHERE row.chat = ?1 AND row.key = ?2", (no, key))?;
        Ok(found.into_iter().next())
    }

    /// The last row of `chat` said no later than `at_ms`.
    pub fn last_until(&self, chat: &str, at_ms: i64) -> Result<Option<Row>> {
        let found = rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.n IS NOT NULL AND row.at_ms <= ?2
                 ORDER BY row.n DESC LIMIT 1",
            (chat_no(&self.db, chat)?, at_ms),
        )?;
        Ok(found.into_iter().next())
    }

    /// The rows of a conversation of `harness` from after `at_ms`.
    pub fn rows_after(&self, harness: &str, conversation: &str, at_ms: i64) -> Result<Vec<Row>> {
        rows(
            &self.db,
            "WHERE chat.harness = ?1 AND chat.conversation = ?2 AND row.at_ms > ?3
                 ORDER BY row.key",
            (harness, conversation, at_ms),
        )
    }

    /// The messages of `chat` with the words `text`, whatever space is around them, said by
    /// `until_ms`.
    pub fn messages(&self, chat: &str, text: &str, until_ms: i64) -> Result<Vec<Row>> {
        let mut found = rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.kind = 'message' AND row.at_ms <= ?2
                 AND instr(row.text, ?3) > 0 ORDER BY row.key",
            (chat_no(&self.db, chat)?, until_ms, text.trim()),
        )?;
        found.retain(|row| row.text.trim() == text.trim());
        Ok(found)
    }

    /// The first message of `chat` that has `words` in it, whoever wrote them, but for the row `not`.
    pub fn first_with(&self, chat: &str, words: &str, not: Option<i64>) -> Result<Option<Row>> {
        let found = rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.kind = 'message' AND row.n IS NOT NULL
                 AND NOT row.erased AND instr(row.text, ?2) > 0 AND row.key IS NOT ?3
                 ORDER BY row.n LIMIT 1",
            (chat_no(&self.db, chat)?, words, not),
        )?;
        Ok(found.into_iter().next())
    }

    /// The last `limit` messages of `chat` that are in their place, the newest first.
    pub fn last_messages(&self, chat: &str, limit: usize) -> Result<Vec<Row>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.n IS NOT NULL AND row.kind = 'message'
                 ORDER BY row.n DESC LIMIT ?2",
            (chat_no(&self.db, chat)?, limit),
        )
    }

    /// Up to `limit` rows of `chat` of one of `kinds`, by their numbers from after `after` until
    /// before `before`.
    pub fn between(
        &self,
        chat: &str,
        kinds: &[Kind],
        (after, before): (i64, i64),
        limit: usize,
    ) -> Result<Vec<Row>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.n > ?2 AND row.n < ?3
                 AND instr(?4, ' ' || row.kind || ' ') > 0 ORDER BY row.n LIMIT ?5",
            (chat_no(&self.db, chat)?, after, before, named(kinds), limit),
        )
    }

    /// Whether `chat` has a notice of the kind `what` (in its data) from after `at_ms`.
    pub fn noticed_after(&self, chat: &str, what: &str, at_ms: i64) -> Result<bool> {
        let mut noticed = self.db.prepare_cached(
            "SELECT 1 FROM row WHERE chat = ?1 AND kind = 'notice' AND at_ms > ?2
                 AND json_extract(data, '$.what') = ?3",
        )?;
        Ok(noticed.exists((chat_no(&self.db, chat)?, at_ms, what))?)
    }

    /// How many rows of `chat` should have words and have none: messages and answers with neither
    /// text nor files, and notices of the kinds `notices` (`what` in their data).
    pub fn wordless(&self, chat: &str, notices: &[&str]) -> Result<i64> {
        let no = chat_no(&self.db, chat)?;
        let notices = notices.join(" ");
        let mut count = self.db.prepare_cached(
            "SELECT count(*) FROM row WHERE chat = ?1 AND NOT erased AND text = '' AND CASE kind
                 WHEN 'notice' THEN
                     instr(' ' || ?2 || ' ', ' ' || json_extract(data, '$.what') || ' ') > 0
                 WHEN 'message' THEN NOT EXISTS
                     (SELECT 1 FROM row_file WHERE chat = row.chat AND key = row.key)
                 ELSE kind = 'answer' END",
        )?;
        Ok(count.query_row((no, notices), |row| row.get(0))?)
    }

    /// The session files read into the chats of a conversation of `harness`, and how far.
    pub fn session_files(
        &self,
        harness: &str,
        conversation: &str,
    ) -> Result<Vec<(String, ReadTo)>> {
        let mut files = self.db.prepare_cached(
            "SELECT path, read_to, mark FROM session_file JOIN chat ON chat.no = chat
             WHERE harness = ?1 AND conversation = ?2",
        )?;
        let files = files.query_map([harness, conversation], |row| {
            let to = ReadTo {
                offset: row.get(1)?,
                mark: row.get(2)?,
            };
            Ok((row.get(0)?, to))
        })?;
        Ok(files.collect::<rusqlite::Result<_>>()?)
    }

    /// The row the harness knows as `source`.
    pub fn find(&self, chat: &str, source: &Source) -> Result<Option<Row>> {
        let no = chat_no(&self.db, chat)?;
        let found = rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.source = ?2 AND row.part = ?3",
            (no, &source.id, source.part),
        )?;
        Ok(found.into_iter().next())
    }

    /// The newest change.
    pub fn position(&self) -> Result<Position> {
        let mut newest = self.db.prepare_cached(
            "SELECT (SELECT id FROM epoch ORDER BY no DESC LIMIT 1), rev FROM log",
        )?;
        let (epoch, rev) = newest.query_row([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut before = self.db.prepare_cached(
            "SELECT id, (SELECT min(began) FROM epoch AS next WHERE next.no > epoch.no)
             FROM epoch ORDER BY no DESC LIMIT ?1 OFFSET 1",
        )?;
        let before = before.query_map([BEFORE], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(Position {
            epoch,
            rev,
            seen: rev,
            before: before.collect::<rusqlite::Result<_>>()?,
        })
    }

    /// Whether this log's changes up to `at` are those that led there: its epoch is one of this
    /// log's, and had come as far as was seen there before the next began.
    pub(crate) fn holds(&self, at: &Position, newest: i64) -> Result<bool> {
        let mut end = self.db.prepare_cached(
            "SELECT (SELECT min(began) FROM epoch AS next WHERE next.no > epoch.no)
             FROM epoch WHERE id = ?1",
        )?;
        let end: Option<Option<i64>> = end.query_row([&at.epoch], |row| row.get(0)).optional()?;
        Ok(end.is_some_and(|end| at.rev.max(at.seen) <= end.unwrap_or(newest)))
    }

    /// Up to `limit` changes after `after`, or from the beginning, across all chats, and no more once
    /// their rows say `bytes`. A position this log never was at, as after an older copy of it was
    /// put back, is [`Error::Elsewhere`].
    pub fn changes(&self, after: Option<&Position>, limit: usize, bytes: usize) -> Result<Changes> {
        let newest = self.position()?;
        let from = match after {
            None => 0,
            Some(at) if self.holds(at, newest.rev)? => at.rev,
            Some(_) => return Err(Error::Elsewhere(newest)),
        };
        let limits = (from, one_more(limit));
        let (found, cut) = rows_of(
            &self.db,
            "WHERE row.rev > ?1 ORDER BY row.rev LIMIT ?2",
            limits,
            bytes,
        )?;
        // Rows after the last one read are left out, so all else after it is too.
        let last = match found.last() {
            Some(row) if cut => row.rev,
            _ => i64::MAX,
        };
        let mut changes: Vec<Change> = found.into_iter().map(Change::Row).collect();
        changes.extend(
            chats(&self.db, "WHERE rev > ?1 ORDER BY rev LIMIT ?2", limits)?
                .into_iter()
                .map(|(rev, chat)| Change::Chat { rev, chat }),
        );
        changes.extend(self.gone(from, limits.1)?.into_iter().map(Change::Gone));
        changes.sort_unstable_by_key(Change::rev);
        let more = cut || changes.len() > limit;
        changes.retain(|change| change.rev() <= last);
        changes.truncate(limit);
        let mut named: Vec<&str> = changes
            .iter()
            .filter_map(|change| match change {
                Change::Row(row) => Some(row.chat.as_str()),
                _ => None,
            })
            .collect();
        named.sort_unstable();
        named.dedup();
        let mut about = Vec::new();
        for id in named {
            about.append(&mut chats(&self.db, "WHERE id = ?1", [id])?);
        }
        let rev = match changes.last() {
            Some(last) if more => last.rev(),
            _ if more => from,
            _ => newest.rev,
        };
        Ok(Changes {
            from: after.cloned(),
            chats: about,
            changes,
            to: Position { rev, ..newest },
            more,
        })
    }

    /// Up to `limit` chats deleted after change `rev`: what a follower may be told ahead of the
    /// rest, since dropping a chat twice changes nothing.
    pub fn gone(&self, rev: i64, limit: i64) -> Result<Vec<Gone>> {
        self.gone_where("rev > ?2 ORDER BY rev", (limit, rev))
    }

    /// Of the deleted chats `which` names, up to the first parameter's.
    pub(crate) fn gone_where(&self, which: &str, params: impl Params) -> Result<Vec<Gone>> {
        let mut gone = self.db.prepare_cached(&format!(
            "SELECT rev, id, harness, conversation FROM gone WHERE {which} LIMIT ?1"
        ))?;
        let gone = gone.query_map(params, |row| {
            Ok(Gone {
                rev: row.get(0)?,
                chat: row.get(1)?,
                harness: row.get(2)?,
                conversation: row.get(3)?,
            })
        })?;
        Ok(gone.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether a reply of `chat` has the picture `hash`.
    pub fn is_replys_picture(&self, chat: &str, hash: &str) -> Result<bool> {
        let no = chat_no(&self.db, chat)?;
        let mut has = self.db.prepare_cached(
            "SELECT 1 FROM row_file JOIN row ON row.chat = row_file.chat AND row.key = row_file.key
             WHERE row_file.chat = ?1 AND row_file.hash = ?2 AND row_file.type LIKE 'image/%'
                 AND row.kind = 'reply' AND NOT row.erased",
        )?;
        Ok(has.exists((no, hash))?)
    }

    /// Up to `limit` bytes of a stored file from `offset` on; none when it is not here.
    pub fn file_part(&self, hash: &str, offset: u64, limit: u64) -> Result<Option<Vec<u8>>> {
        let known = self
            .db
            .prepare_cached("SELECT 1 FROM file WHERE hash = ?1")?
            .exists([hash])?;
        if !known {
            return Ok(None);
        }
        let mut file = match fs::File::open(self.files.join(hash)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        file.seek(SeekFrom::Start(offset))?;
        let mut part = Vec::new();
        file.take(limit).read_to_end(&mut part)?;
        Ok(Some(part))
    }

    /// How far the session file at `path` has been read into `chat`.
    pub fn read_to(&self, chat: &str, path: &str) -> Result<ReadTo> {
        let no = chat_no(&self.db, chat)?;
        let mut read = self.db.prepare_cached(
            "SELECT read_to, mark FROM session_file WHERE chat = ?1 AND path = ?2",
        )?;
        let to = read.query_row((no, path), |row| {
            Ok(ReadTo {
                offset: row.get(0)?,
                mark: row.get(1)?,
            })
        });
        Ok(to.optional()?.unwrap_or_default())
    }
}

/// The names of `kinds`, a space around each.
fn named(kinds: &[Kind]) -> String {
    let names: String = kinds
        .iter()
        .map(|kind| format!("{} ", kind.as_str()))
        .collect();
    format!(" {names}")
}

pub(crate) fn one_more(limit: usize) -> i64 {
    i64::try_from(limit).map_or(i64::MAX, |limit| limit.saturating_add(1))
}

/// Chats with their change numbers.
pub(crate) fn chats(db: &Connection, which: &str, params: impl Params) -> Result<Vec<(i64, Chat)>> {
    let mut chats = db.prepare_cached(&format!("{CHAT} {which}"))?;
    let chats = chats.query_map(params, |row| {
        let chat = Chat {
            id: row.get(0)?,
            home: row.get(1)?,
            term: row.get(2)?,
            harness: row.get(3)?,
            conversation: row.get(4)?,
            project: row.get(5)?,
            title: row.get(6)?,
            created_ms: row.get(7)?,
            read_n: row.get(8)?,
            muted: row.get(9)?,
            moved_from: row.get(10)?,
        };
        Ok((row.get(11)?, chat))
    })?;
    Ok(chats.collect::<rusqlite::Result<_>>()?)
}

/// Whole rows, with their files. The rows of a chat being deleted are none.
pub(crate) fn rows(db: &Connection, which: &str, params: impl Params) -> Result<Vec<Row>> {
    Ok(rows_of(db, which, params, usize::MAX)?.0)
}

/// The first of those rows, up to the one with which they say `bytes`; and whether that left any out.
pub(crate) fn rows_of(
    db: &Connection,
    which: &str,
    params: impl Params,
    bytes: usize,
) -> Result<(Vec<Row>, bool)> {
    let mut said = 0;
    let mut statement = db.prepare_cached(&format!("{ROW} {which}"))?;
    let mut files = db.prepare_cached(
        "SELECT file.hash, file.size, row_file.type FROM row_file JOIN file USING (hash)
         WHERE row_file.chat = ?1 AND row_file.key = ?2 ORDER BY row_file.place",
    )?;
    let mut found = statement.query(params)?;
    let mut rows = Vec::new();
    while let Some(row) = found.next()? {
        if said >= bytes {
            return Ok((rows, true));
        }
        let kind: String = row.get(4)?;
        let state: Option<String> = row.get(5)?;
        let source: Option<String> = row.get(10)?;
        let key = row.get(1)?;
        let files = files.query_map((row.get::<_, i64>(16)?, key), |file| {
            Ok(File {
                hash: file.get(0)?,
                size: file.get(1)?,
                media_type: file.get(2)?,
            })
        })?;
        rows.push(Row {
            chat: row.get(0)?,
            key,
            n: row.get(2)?,
            rev: row.get(3)?,
            kind: Kind::parse(&kind).ok_or(Error::Damaged)?,
            state: match state {
                Some(state) => Some(State::parse(&state).ok_or(Error::Damaged)?),
                None => None,
            },
            why: row.get(6)?,
            sender: row.get(7)?,
            at_ms: row.get(8)?,
            about: row.get(9)?,
            source: match source {
                Some(id) => Some(Source {
                    id,
                    part: row.get(11)?,
                }),
                None => None,
            },
            request: row.get(12)?,
            erased: row.get(13)?,
            text: row.get(14)?,
            data: row.get(15)?,
            files: files.collect::<rusqlite::Result<_>>()?,
        });
        let last = rows.last();
        said += last.map_or(0, |row| {
            row.text.len() + row.data.as_ref().map_or(0, String::len)
        });
    }
    Ok((rows, false))
}
