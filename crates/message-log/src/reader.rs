//! What an app reads: the list of chats, a page, and what is new since. The same from the log of
//! the computer itself and from its copy, which answers with the place in its home's changes that
//! it stands at, so an app may go from one to the other and keep what it has.

use crate::{
    Copied, Log,
    copy::NOT_HEARD,
    read::{chats, one_more, rows_of},
    types::*,
};
use rusqlite::OptionalExtension;
use std::collections::HashSet;

/// The most changes a reader is led through; one further back reads anew.
const FAR: i64 = 20_000;

impl Log {
    /// Every chat, in no order.
    pub fn kept(&self) -> Result<Vec<Kept>> {
        chats(&self.db, "ORDER BY no", [])?
            .into_iter()
            .map(|(_, chat)| self.newest(chat))
            .collect()
    }

    /// Up to `limit` rows of `chat` before the number `before`, or its newest, and no more once they
    /// say `bytes`.
    pub fn read_page(
        &self,
        chat: &str,
        before: Option<i64>,
        limit: usize,
        bytes: usize,
    ) -> Result<Page> {
        self.page_of(chat, before, limit, bytes)
    }

    /// What is new after `after`: up to `limit` rows of the chats `open`, and no more once they say
    /// `bytes`, and which others changed.
    pub fn news(
        &self,
        after: &Position,
        open: &[String],
        limit: usize,
        bytes: usize,
    ) -> Result<News> {
        let now = self.position()?;
        if !self.holds(after, now.rev)? {
            return Ok(News::Anew);
        }
        self.after(after.rev, now, open, limit, bytes)
    }

    /// Whether it has a chat of this conversation of `harness`.
    pub fn has_conversation(&self, harness: &str, conversation: &str) -> Result<bool> {
        Ok(!self.chats_of(harness, conversation)?.is_empty())
    }

    fn newest(&self, chat: Chat) -> Result<Kept> {
        let mut newest = self.db.prepare_cached(
            "SELECT n, at_ms FROM row WHERE chat = (SELECT no FROM chat WHERE id = ?1)
                 AND n IS NOT NULL ORDER BY n DESC LIMIT 1",
        )?;
        let newest: Option<(i64, i64)> = newest
            .query_row([&chat.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let (n, at_ms) = newest.unwrap_or((0, chat.created_ms));
        Ok(Kept { chat, n, at_ms })
    }

    fn after(
        &self,
        from: i64,
        now: Position,
        open: &[String],
        limit: usize,
        bytes: usize,
    ) -> Result<News> {
        if now.rev - from > FAR {
            return Ok(News::Anew);
        }
        let open = serde_json::to_string(open).map_err(|_| Error::Damaged)?;
        // `+`: by what changed, however long the open chats are.
        let (mut rows, cut) = rows_of(
            &self.db,
            "WHERE row.rev > ?1 AND +chat.id IN (SELECT value FROM json_each(?3))
             ORDER BY row.rev LIMIT ?2",
            (from, one_more(limit), open),
            bytes,
        )?;
        let more = cut || rows.len() > limit;
        rows.truncate(limit);
        let rev = match rows.last() {
            Some(last) if more => last.rev,
            _ => now.rev,
        };
        let changed = chats(
            &self.db,
            "WHERE rev > ?1 OR no IN (SELECT chat FROM row WHERE rev > ?1) ORDER BY no",
            [from],
        )?;
        let changed = changed.into_iter().map(|(_, chat)| self.newest(chat));
        Ok(News::After(After {
            rows,
            chats: changed.collect::<Result<_>>()?,
            gone: self.gone(from, i64::MAX)?,
            at: Position { rev, ..now },
            more,
        }))
    }
}

/// Like [`Log`]'s. What an earlier copy alone has is in the list and can be read too; nothing in it
/// changes any more.
impl Copied {
    /// None in a copy that has nothing yet.
    pub fn position(&self) -> Result<Option<Position>> {
        self.stands()
    }

    pub fn kept(&self) -> Result<Vec<Kept>> {
        let mut kept = self.now.kept()?;
        let named = |kept: &Kept| {
            let conversation = kept.chat.conversation.clone();
            conversation.map(|conversation| (kept.chat.harness.clone(), conversation))
        };
        let mut known: HashSet<_> = kept.iter().filter_map(named).collect();
        let mut listed: HashSet<_> = kept.iter().map(|kept| kept.chat.id.clone()).collect();
        for log in self.earlier()? {
            for one in log.kept()? {
                let again = named(&one).is_some_and(|name| !known.insert(name));
                if !again && listed.insert(one.chat.id.clone()) {
                    kept.push(one);
                }
            }
        }
        Ok(kept)
    }

    pub fn chat(&self, id: &str) -> Result<Chat> {
        self.wherever(|log| log.chat(id))
    }

    pub fn read_page(
        &self,
        chat: &str,
        before: Option<i64>,
        limit: usize,
        bytes: usize,
    ) -> Result<Page> {
        let at = self.stands()?.ok_or(Error::NoChat)?;
        let page = self.wherever(|log| log.page_of(chat, before, limit, bytes))?;
        Ok(Page { at, ..page })
    }

    /// As [`Log::said`].
    pub fn said(&self, chat: &str, before: Option<i64>, limit: usize) -> Result<Vec<Row>> {
        self.wherever(|log| log.said(chat, before, limit))
    }

    /// As [`Log::open_messages`], of the newest copy: nothing is on its way in an earlier one.
    pub fn open_messages(&self, chat: &str) -> Result<Vec<Row>> {
        self.now.open_messages(chat)
    }

    /// As [`Log::row`].
    pub fn row(&self, chat: &str, key: i64) -> Result<Option<Row>> {
        self.wherever(|log| log.row(chat, key))
    }

    /// As [`Log::last_until`].
    pub fn last_until(&self, chat: &str, at_ms: i64) -> Result<Option<Row>> {
        self.wherever(|log| log.last_until(chat, at_ms))
    }

    pub fn news(
        &self,
        after: &Position,
        open: &[String],
        limit: usize,
        bytes: usize,
    ) -> Result<News> {
        let Some(now) = self.stands()? else {
            return Ok(News::Behind);
        };
        let reached = after.rev.max(after.seen);
        let until = |place: &Position, epoch: &str| {
            let mut before = place.before.iter();
            before.find(|(id, _)| id == epoch).map(|(_, until)| *until)
        };
        let behind = if after.epoch == now.epoch {
            after.rev > now.rev || after.seen > now.seen
        } else if let Some(until) = until(&now, &after.epoch) {
            if reached > until {
                return Ok(News::Anew);
            }
            after.rev > now.rev
        } else if until(after, &now.epoch).is_some_and(|until| now.rev <= until) {
            true
        } else {
            return Ok(News::Anew);
        };
        if behind {
            return Ok(News::Behind);
        }
        let mut news = self.now.after(after.rev, now, open, limit, bytes)?;
        if let News::After(news) = &mut news {
            // Deleted here while its home is off, which has not said so yet.
            news.gone
                .extend(self.now.gone_where(NOT_HEARD, (i64::MAX,))?);
        }
        Ok(news)
    }

    pub fn file_part(&self, hash: &str, offset: u64, limit: u64) -> Result<Option<Vec<u8>>> {
        if let Some(part) = self.now.file_part(hash, offset, limit)? {
            return Ok(Some(part));
        }
        for log in self.earlier()? {
            if let Some(part) = log.file_part(hash, offset, limit)? {
                return Ok(Some(part));
            }
        }
        Ok(None)
    }

    /// Reads from this copy, or from the latest earlier one that has the chat.
    fn wherever<T>(&self, read: impl Fn(&Log) -> Result<T>) -> Result<T> {
        match read(&self.now) {
            Err(Error::NoChat) => {}
            done => return done,
        }
        for log in self.earlier()? {
            match read(&log) {
                Err(Error::NoChat | Error::Gone) => {}
                done => return done,
            }
        }
        Err(Error::NoChat)
    }
}
