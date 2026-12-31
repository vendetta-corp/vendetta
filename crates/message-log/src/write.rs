//! Writing the log: chats, messages as they are accepted and settled, and rows from the session.

use crate::{Log, chat_no, next_rev, read::rows, types::*};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt::Write, fs, path::Path};

impl Log {
    /// Adds `chat`, or describes it anew. A deleted one stays deleted; a new one with a deleted
    /// chat's conversation is taken, since its owner may resume that: ask [`Log::was_deleted`].
    /// An earlier home's description changes nothing, and what was read stays read.
    pub fn put_chat(&mut self, chat: &Chat) -> Result<()> {
        let mut read_n = chat.read_n;
        match self.chat(&chat.id) {
            Ok(known) => {
                read_n = read_n.max(known.read_n);
                let same = Chat {
                    read_n,
                    ..chat.clone()
                } == known;
                if same || chat.term < known.term {
                    return Ok(());
                }
            }
            Err(Error::NoChat) => {}
            Err(error) => return Err(error),
        }
        let writing = self.begin()?;
        let rev = next_rev(&writing)?;
        let chat = Chat {
            read_n,
            ..chat.clone()
        };
        write_chat(&writing, rev, &chat)?;
        Ok(writing.commit()?)
    }

    /// Accepts a message for the agent: it waits, and once this returns it is on the disk. One
    /// already accepted is answered as it is now. With too little room it is turned away.
    pub fn accept(&mut self, chat: &str, message: &Message) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        if let Some(row) = by_request(&self.db, no, &message.request)? {
            return Ok(row);
        }
        self.disk.accepts()?;
        let folder = self.files.clone();
        let writing = self.begin()?;
        let key = insert(&writing, &folder, no, &waiting(message))?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Takes a message that is never to be given: cancelled from the start, so that its request is
    /// taken by nothing later.
    pub fn refuse(&mut self, chat: &str, message: &Message) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        self.disk.accepts()?;
        let folder = self.files.clone();
        let writing = self.begin()?;
        let never = New {
            state: Some(State::Cancelled),
            ..waiting(message)
        };
        let key = insert(&writing, &folder, no, &never)?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Takes the message of the cancelled row `key` again, as one that waits: that row stays, left
    /// empty, and the request is the new one's.
    pub fn accept_again(&mut self, chat: &str, key: i64, message: &Message) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        let before = by_key(&self.db, no, key)?;
        if before.state != Some(State::Cancelled) {
            return Err(before.state.map_or(Error::NoRow, Error::Settled));
        }
        self.disk.accepts()?;
        let folder = self.files.clone();
        let writing = self.begin()?;
        // First: a copy, which takes the rows in this order, has a request once too.
        writing
            .prepare_cached(
                "UPDATE row SET why = NULL, rev = ?3, request = NULL, erased = 1, text = '',
                     data = NULL
                 WHERE chat = ?1 AND key = ?2",
            )?
            .execute(params![no, key, next_rev(&writing)?])?;
        let key = insert(&writing, &folder, no, &waiting(message))?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Notes that a message is about to be handed over, for the first time or again: from here on
    /// nobody but the harness can say that it never arrived. `data` replaces what the row said
    /// besides its words.
    pub fn give(&mut self, chat: &str, key: i64, data: Option<&str>) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        let now = by_key(&self.db, no, key)?.state.ok_or(Error::NoRow)?;
        if now.numbered() {
            return Err(Error::Settled(now));
        }
        let writing = self.begin()?;
        let rev = next_rev(&writing)?;
        writing
            .prepare_cached(
                "UPDATE row SET state = ?3, why = NULL, rev = ?4, data = coalesce(?5, data)
                 WHERE chat = ?1 AND key = ?2",
            )?
            .execute(params![no, key, State::Given.as_str(), rev, data])?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Moves a message on: given, waiting again, cancelled, refused, or unknown. One that ended
    /// gets its place in the chat. Asking for the state it is in changes at most the reason.
    pub fn settle(&mut self, chat: &str, key: i64, to: State, why: Option<&str>) -> Result<Row> {
        self.settle_as(chat, key, to, why, None)
    }

    /// As [`Self::settle`], and `data` replaces what the row said besides its words, at once.
    pub fn settle_as(
        &mut self,
        chat: &str,
        key: i64,
        to: State,
        why: Option<&str>,
        data: Option<&str>,
    ) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        let row = by_key(&self.db, no, key)?;
        let now = row.state.ok_or(Error::NoRow)?;
        if now == to && row.why.as_deref() == why && data.is_none() {
            return Ok(row);
        }
        if now != to && !now.may_become(to) {
            return Err(Error::Settled(now));
        }
        let writing = self.begin()?;
        let n = place(&writing, no, row.n, to)?;
        let rev = next_rev(&writing)?;
        writing
            .prepare_cached(
                "UPDATE row SET state = ?3, why = ?4, n = ?5, rev = ?6, data = coalesce(?7, data)
                 WHERE chat = ?1 AND key = ?2",
            )?
            .execute(params![no, key, to.as_str(), why, n, rev, data])?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Makes one of two rows, when a reader that knew no requests wrote the given message `key` as
    /// a row of its own: that row stays, with the message's request and data, and the other is left
    /// empty. None when there is no such row.
    pub fn join(&mut self, chat: &str, key: i64, read: Read) -> Result<Option<Row>> {
        let no = chat_no(&self.db, chat)?;
        let sent = by_key(&self.db, no, key)?;
        if sent.state != Some(State::Given) || sent.request.is_none() {
            return Ok(None);
        }
        let since_ms = match read {
            Read::As(_) => i64::MIN,
            Read::Since(ms) => ms,
        };
        let since = rows(
            &self.db,
            "WHERE row.chat = ?1 AND row.at_ms >= ?2 AND row.kind = 'message'
                 AND row.state = 'read' AND row.source IS NOT NULL AND row.request IS NULL
                 AND NOT row.erased ORDER BY row.n",
            (no, since_ms),
        )?;
        let is_it = |row: &Row| match read {
            Read::As(source) => row.source.as_ref() == Some(source),
            Read::Since(_) => row.text.trim() == sent.text.trim(),
        };
        let Some(read) = since.into_iter().find(is_it) else {
            return Ok(None);
        };
        let writing = self.begin()?;
        let n = place(&writing, no, sent.n, State::Cancelled)?;
        // First: a copy, which takes the rows in this order, has a request once too.
        writing
            .prepare_cached(
                "UPDATE row SET state = ?3, why = NULL, n = ?4, rev = ?5, request = NULL,
                     erased = 1, text = '', data = NULL
                 WHERE chat = ?1 AND key = ?2",
            )?
            .execute(params![
                no,
                key,
                State::Cancelled.as_str(),
                n,
                next_rev(&writing)?
            ])?;
        writing
            .prepare_cached(
                "UPDATE row SET sender = ?3, at_ms = ?4, request = ?5, text = ?6, data = ?7,
                     rev = ?8
                 WHERE chat = ?1 AND key = ?2",
            )?
            .execute(params![
                no,
                read.key,
                sent.sender,
                sent.at_ms,
                sent.request,
                sent.text,
                sent.data,
                next_rev(&writing)?,
            ])?;
        let row = by_key(&writing, no, read.key)?;
        writing.commit()?;
        Ok(Some(row))
    }

    /// Replaces what the row of a message that still waits says besides its words.
    pub fn note(&mut self, chat: &str, key: i64, data: &str) -> Result<Row> {
        self.change(chat, key, "data", data)
    }

    /// Changes the words of a message that still waits.
    pub fn edit(&mut self, chat: &str, key: i64, text: &str) -> Result<Row> {
        self.disk.accepts()?;
        self.change(chat, key, "text", text)
    }

    /// Changes the words of a message that still waits, and what its row says besides, at once.
    pub fn rewrite(&mut self, chat: &str, key: i64, text: &str, data: &str) -> Result<Row> {
        self.disk.accepts()?;
        let set = "text = ?3, rev = ?4, data = ?5";
        self.update(chat, key, set, &[text, data])
    }

    /// Gives a message that still waits its words and what its row says besides, at once; it waits
    /// for no reason any more.
    pub fn complete(&mut self, chat: &str, key: i64, text: &str, data: &str) -> Result<Row> {
        self.disk.accepts()?;
        let set = "text = ?3, rev = ?4, data = ?5, why = NULL";
        self.update(chat, key, set, &[text, data])
    }

    /// Sets the `column` of a message that still waits.
    fn change(&mut self, chat: &str, key: i64, column: &str, to: &str) -> Result<Row> {
        self.update(chat, key, &format!("{column} = ?3, rev = ?4"), &[to])
    }

    /// Of a message that still waits: `set`, with the first of `to` as `?3` and the rest from `?5` on.
    fn update(&mut self, chat: &str, key: i64, set: &str, to: &[&str]) -> Result<Row> {
        let no = chat_no(&self.db, chat)?;
        let now = by_key(&self.db, no, key)?.state.ok_or(Error::NoRow)?;
        if now != State::Waiting {
            return Err(Error::Settled(now));
        }
        let writing = self.begin()?;
        let rev = next_rev(&writing)?;
        let mut values: Vec<rusqlite::types::Value> =
            vec![no.into(), key.into(), to[0].to_owned().into(), rev.into()];
        values.extend(to[1..].iter().map(|to| (*to).to_owned().into()));
        writing
            .prepare_cached(&format!(
                "UPDATE row SET {set} WHERE chat = ?1 AND key = ?2"
            ))?
            .execute(rusqlite::params_from_iter(values))?;
        let row = by_key(&writing, no, key)?;
        writing.commit()?;
        Ok(row)
    }

    /// Writes what a session says, in its order, and with it how far its file (`read_to`, by
    /// path) was read: all of it or nothing. An entry whose source is here already changes that
    /// row when it says something else, and keeps its place.
    pub fn append(
        &mut self,
        chat: &str,
        entries: &[Entry],
        read_to: Option<(&str, ReadTo)>,
    ) -> Result<()> {
        let no = chat_no(&self.db, chat)?;
        let folder = self.files.clone();
        let writing = self.begin()?;
        for entry in entries {
            write_entry(&writing, &folder, no, entry)?;
        }
        if let Some(read_to) = read_to {
            note_read(&writing, no, read_to)?;
        }
        Ok(writing.commit()?)
    }

    /// Puts the rows into the order their session file, read again to its end, has them in
    /// (`order`), and notes how far that was. Rows it does not name stay behind the one before
    /// them. Only for taking in what an earlier reader left out: a row's place is else its own
    /// for good.
    pub fn put_in_order(
        &mut self,
        chat: &str,
        order: &[Source],
        read_to: (&str, ReadTo),
    ) -> Result<()> {
        let no = chat_no(&self.db, chat)?;
        let mut places = HashMap::new();
        for (place, source) in order.iter().enumerate() {
            places.entry(source).or_insert(place + 1);
        }
        let writing = self.begin()?;
        let mut rows = Vec::new();
        {
            let mut all = writing.prepare_cached(
                "SELECT key, n, source, part FROM row WHERE chat = ?1 AND n IS NOT NULL ORDER BY n",
            )?;
            let mut all = all.query([no])?;
            let mut place = 0;
            while let Some(row) = all.next()? {
                let (key, n): (i64, i64) = (row.get(0)?, row.get(1)?);
                if let Some(id) = row.get(2)? {
                    let part = row.get(3)?;
                    place = places.get(&Source { id, part }).copied().unwrap_or(place);
                }
                rows.push((place, key, n));
            }
        }
        rows.sort_by_key(|(place, ..)| *place);
        let moved: Vec<(i64, i64)> = (1..)
            .zip(&rows)
            .filter(|(to, (_, _, n))| to != n)
            .map(|(to, (_, key, _))| (*key, to))
            .collect();
        for (key, _) in &moved {
            writing
                .prepare_cached("UPDATE row SET n = NULL WHERE chat = ?1 AND key = ?2")?
                .execute((no, key))?;
        }
        for (key, to) in &moved {
            writing
                .prepare_cached("UPDATE row SET n = ?3, rev = ?4 WHERE chat = ?1 AND key = ?2")?
                .execute((no, key, to, next_rev(&writing)?))?;
        }
        note_read(&writing, no, read_to)?;
        Ok(writing.commit()?)
    }
}

fn note_read(db: &Connection, no: i64, (path, to): (&str, ReadTo)) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO session_file (chat, path, read_to, mark) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (chat, path) DO UPDATE SET read_to = ?3, mark = ?4",
    )?
    .execute((no, path, to.offset, to.mark))?;
    Ok(())
}

fn write_entry(db: &Connection, folder: &Path, no: i64, entry: &Entry) -> Result<()> {
    let known = rows(
        db,
        "WHERE row.chat = ?1 AND row.source = ?2 AND row.part = ?3",
        (no, &entry.source.id, entry.source.part),
    )?
    .pop();
    let sent = match &entry.request {
        Some(request) => by_request(db, no, request)?,
        None => None,
    };
    if let Some(sent) = sent {
        return match (&sent.source, known) {
            (None, None) => {
                // Its pictures come with its record; its words are those that were sent.
                if sent.files.is_empty() {
                    attach(db, folder, no, sent.key, &entry.content.files)?;
                }
                arrive(db, no, &sent, &entry.source)
            }
            (Some(source), _) if *source == entry.source => Ok(()),
            _ => Err(Error::Tied),
        };
    }
    let Some(known) = known else {
        let message = entry.kind == Kind::Message;
        insert(
            db,
            folder,
            no,
            &New {
                kind: entry.kind,
                state: message.then_some(State::Read),
                why: None,
                source: Some(&entry.source),
                request: entry.request.as_deref(),
                content: &entry.content,
            },
        )?;
        return Ok(());
    };
    // A message sent through us keeps its own words, and an erased row stays empty.
    if known.request.is_some() || known.erased {
        return Ok(());
    }
    let files = described(&entry.content.files);
    if says(&known, entry, &files) {
        return Ok(());
    }
    let content = &entry.content;
    let state = (entry.kind == Kind::Message).then_some(State::Read.as_str());
    db.prepare_cached(
        "UPDATE row SET rev = ?3, kind = ?4, state = ?5, sender = ?6, at_ms = ?7, about = ?8,
                        text = ?9, data = ?10
         WHERE chat = ?1 AND key = ?2",
    )?
    .execute(params![
        no,
        known.key,
        next_rev(db)?,
        entry.kind.as_str(),
        state,
        content.sender,
        content.at_ms,
        content.about,
        content.text,
        content.data,
    ])?;
    if known.files != files {
        db.prepare_cached("DELETE FROM row_file WHERE chat = ?1 AND key = ?2")?
            .execute((no, known.key))?;
        attach(db, folder, no, known.key, &entry.content.files)?;
    }
    Ok(())
}

/// The session has the message sent: it is read, whatever we thought, and takes its place.
fn arrive(db: &Connection, no: i64, sent: &Row, source: &Source) -> Result<()> {
    let n = place(db, no, sent.n, State::Read)?;
    db.prepare_cached(
        "UPDATE row SET state = ?3, why = NULL, n = ?4, source = ?5, part = ?6, rev = ?7
         WHERE chat = ?1 AND key = ?2",
    )?
    .execute(params![
        no,
        sent.key,
        State::Read.as_str(),
        n,
        source.id,
        source.part,
        next_rev(db)?,
    ])?;
    Ok(())
}

fn says(row: &Row, entry: &Entry, files: &[File]) -> bool {
    let content = &entry.content;
    row.kind == entry.kind
        && row.sender == content.sender
        && row.at_ms == content.at_ms
        && row.about == content.about
        && row.text == content.text
        && row.data == content.data
        && row.files == files
}

struct New<'a> {
    kind: Kind,
    state: Option<State>,
    why: Option<&'a str>,
    source: Option<&'a Source>,
    request: Option<&'a str>,
    content: &'a Content,
}

/// The row of a message that waits.
fn waiting(message: &Message) -> New<'_> {
    New {
        kind: Kind::Message,
        state: Some(State::Waiting),
        why: message.why.as_deref(),
        source: None,
        request: Some(&message.request),
        content: &message.content,
    }
}

fn insert(db: &Connection, folder: &Path, no: i64, new: &New) -> Result<i64> {
    let key: i64 = db
        .prepare_cached("SELECT coalesce(max(key), 0) + 1 FROM row WHERE chat = ?1")?
        .query_row([no], |row| row.get(0))?;
    let n = place(db, no, None, new.state.unwrap_or(State::Read))?;
    db.prepare_cached(
        "INSERT INTO row (chat, key, n, rev, kind, state, why, sender, at_ms, about, source, part,
                          request, text, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?
    .execute(params![
        no,
        key,
        n,
        next_rev(db)?,
        new.kind.as_str(),
        new.state.map(State::as_str),
        new.why,
        new.content.sender,
        new.content.at_ms,
        new.content.about,
        new.source.map(|source| &source.id),
        new.source.map(|source| source.part),
        new.request,
        new.content.text,
        new.content.data,
    ])?;
    attach(db, folder, no, key, &new.content.files)?;
    Ok(key)
}

/// Gives a row its files. Their bytes are on the disk before the row that names them is; what no row
/// came to name is removed at the next open.
fn attach(db: &Connection, folder: &Path, no: i64, key: i64, files: &[NewFile]) -> Result<()> {
    for (place, (file, new)) in (0_i64..).zip(described(files).iter().zip(files)) {
        let path = folder.join(&file.hash);
        if !fs::metadata(&path).is_ok_and(|there| there.len() == new.bytes.len() as u64) {
            vendetta_safe_fs::write_private(&path, &new.bytes)?;
        }
        db.prepare_cached("INSERT INTO file (hash, size) VALUES (?1, ?2) ON CONFLICT DO NOTHING")?
            .execute((&file.hash, file.size))?;
        db.prepare_cached("DELETE FROM found_file WHERE hash = ?1")?
            .execute([&file.hash])?;
        db.prepare_cached(
            "INSERT INTO row_file (chat, key, place, hash, type) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute((no, key, place, &file.hash, &file.media_type))?;
    }
    Ok(())
}

fn described(files: &[NewFile]) -> Vec<File> {
    let describe = |file: &NewFile| {
        let mut hash = String::with_capacity(64);
        for byte in Sha256::digest(&file.bytes) {
            let _ = write!(hash, "{byte:02x}");
        }
        File {
            hash,
            size: file.bytes.len() as i64,
            media_type: file.media_type.clone(),
        }
    };
    files.iter().map(describe).collect()
}

/// The number a row in `state` has: the one it was given, the next, or none yet.
pub(crate) fn place(
    db: &Connection,
    no: i64,
    given: Option<i64>,
    state: State,
) -> Result<Option<i64>> {
    if given.is_some() || !state.numbered() {
        return Ok(given);
    }
    let next = db
        .prepare_cached("SELECT coalesce(max(n), 0) + 1 FROM row WHERE chat = ?1")?
        .query_row([no], |row| row.get(0))
        .optional()?;
    Ok(next)
}

pub(crate) fn by_key(db: &Connection, no: i64, key: i64) -> Result<Row> {
    rows(db, "WHERE row.chat = ?1 AND row.key = ?2", (no, key))?
        .pop()
        .ok_or(Error::NoRow)
}

fn by_request(db: &Connection, no: i64, request: &str) -> Result<Option<Row>> {
    Ok(rows(
        db,
        "WHERE row.chat = ?1 AND row.request = ?2",
        (no, request),
    )?
    .pop())
}

pub(crate) fn write_chat(db: &Connection, rev: i64, chat: &Chat) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO chat (id, rev, home, term, harness, conversation, project, title,
                           created_ms, read_n, muted, moved_from)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT (id) DO UPDATE SET rev = ?2, home = ?3, term = ?4, harness = ?5,
             conversation = ?6, project = ?7, title = ?8, created_ms = ?9, read_n = ?10,
             muted = ?11, moved_from = ?12",
    )?
    .execute(params![
        chat.id,
        rev,
        chat.home,
        chat.term,
        chat.harness,
        chat.conversation,
        chat.project,
        chat.title,
        chat.created_ms,
        chat.read_n,
        chat.muted,
        chat.moved_from,
    ])?;
    Ok(())
}
