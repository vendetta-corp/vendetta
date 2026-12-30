//! The reply an agy in a terminal writes now, for those who read along: agy keeps the step under
//! way in the conversation's own database (`antigravity-cli/conversations/ID.db`, SQLite in WAL
//! mode), its transcript only gets whole ones. Read only while a read waits.
//!
//! The database's format is agy's own and undocumented: only what fits is read, and anything else
//! is no text, so that the finished step in the transcript is all there is.

use crate::{index, log, tail::Tail, valid_id};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant, SystemTime},
};
use vendetta_harness::{
    live::{Answer, LINGER, Live, MAX_LIVE_WAIT_MS},
    wire::LiveRead,
};

/// How often a waiting read looks while agy writes a step, and while it writes none.
const WRITING: Duration = Duration::from_millis(100);
const QUIET: Duration = Duration::from_millis(300);
/// How long a step's row may take to come once nothing more is written of it.
const ROW: Duration = Duration::from_secs(2);
/// The longest a look waits on agy's lock.
const BUSY: Duration = Duration::from_millis(50);
/// A step larger than this is not read.
const MAX_STEP: i64 = 4 * 1024 * 1024;

/// A reply's step under way, as agy numbers its kinds and states.
const UNDER_WAY: &str = "SELECT idx, step_payload FROM steps
    WHERE status = 8 AND step_type = 15 AND step_format = 0 AND length(step_payload) <= ?1
    ORDER BY idx DESC LIMIT 1";
/// Where a reply's step holds its text so far.
const REPLY: u64 = 20;
const TEXT: u64 = 1;

/// The conversations read along now.
static FOLLOWED: Mutex<Option<HashMap<String, Followed>>> = Mutex::new(None);

struct Followed {
    writing: Arc<Mutex<Writing>>,
    until: Instant,
}

/// Answers `read`, waiting on the caller's thread; `None` only where nothing can be read.
pub(crate) fn read(read: &LiveRead) -> Option<Answer> {
    if !valid_id(&read.session_id) {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(read.wait_ms.min(MAX_LIVE_WAIT_MS));
    let writing = followed(&read.session_id, deadline + LINGER)?;
    loop {
        let (answer, next) = {
            let mut writing = writing.lock().unwrap_or_else(PoisonError::into_inner);
            writing.look(Instant::now());
            (writing.live.read(read.after.as_deref()), writing.next())
        };
        let left = deadline.saturating_duration_since(Instant::now());
        if answer.news() || left.is_zero() {
            return Some(answer);
        }
        std::thread::sleep(next.min(left));
    }
}

/// What is known of conversation `id`, kept `until` then; what nobody reads any more is dropped.
fn followed(id: &str, until: Instant) -> Option<Arc<Mutex<Writing>>> {
    let mut all = FOLLOWED.lock().unwrap_or_else(PoisonError::into_inner);
    let all = all.get_or_insert_default();
    let now = Instant::now();
    all.retain(|_, followed| followed.until > now);
    if let Some(followed) = all.get_mut(id) {
        followed.until = followed.until.max(until);
        return Some(followed.writing.clone());
    }
    let writing = Arc::new(Mutex::new(Writing::new(&index::data_dir(None)?, id)?));
    let followed = Followed {
        writing: writing.clone(),
        until,
    };
    all.insert(id.to_owned(), followed);
    Some(writing)
}

/// A step shown whose row is still to come.
struct Step {
    step: u64,
    /// Its block's, for the readers.
    number: u64,
    text: String,
    /// Until when its row may come, once nothing more is written of it.
    ended: Option<Instant>,
}

/// A look at the step under way: its number and its text so far.
type Look = Option<(u64, String)>;

struct Writing {
    database: PathBuf,
    /// The database's log when it was read last: agy's every write changes it.
    log: Option<(u64, SystemTime)>,
    /// What that read found.
    found: Look,
    tail: Tail,
    live: Live,
    next: u64,
    /// Oldest first.
    open: Vec<Step>,
    /// The step under way nothing is shown of: it began before anybody read, or its row came. Only
    /// that one, as agy gives the numbers again after a `/rewind`.
    passed: Option<u64>,
}

impl Writing {
    fn new(data: &Path, id: &str) -> Option<Self> {
        let mut writing = Self {
            database: data.join("conversations").join(format!("{id}.db")),
            log: None,
            found: None,
            // Before the database is read: a row that comes meanwhile is of a step passed over.
            tail: Tail::end_of(data, id),
            live: Live::new(vendetta_keeper::nonce().ok()?),
            next: 0,
            open: Vec::new(),
            passed: None,
        };
        writing.renew();
        writing.passed = writing.found.as_ref().map(|(step, _)| *step);
        Some(writing)
    }

    /// Reads the database again if agy wrote into it.
    fn renew(&mut self) {
        // Without a log no agy has it open, and reading would make one.
        let path = self.database.with_extension("db-wal");
        let log = (path.metadata().ok()).and_then(|log| Some((log.len(), log.modified().ok()?)));
        if log.is_none() {
            (self.log, self.found) = (None, None);
        } else if log != self.log
            && let Ok(found) = under_way(&self.database)
        {
            (self.log, self.found) = (log, found);
        }
    }

    fn look(&mut self, now: Instant) {
        self.renew();
        let step = self.found.as_ref().map(|(step, _)| *step);
        if self.passed != step {
            self.passed = None;
        }
        for open in &mut self.open {
            if Some(open.step) != step {
                open.ended.get_or_insert(now + ROW);
            }
        }
        if let Some((step, text)) = self.found.clone().filter(|_| self.passed.is_none()) {
            self.wrote(step, text);
        }
        for row in self.tail.read() {
            if row.value["type"] == "PLANNER_RESPONSE" {
                self.row(&row.id, &row.value);
            }
        }
        // What no row came for is no part of the reply.
        while let Some(at) =
            (self.open.iter()).position(|open| open.ended.is_some_and(|by| now >= by))
        {
            self.live.take_back(self.open.remove(at).number);
        }
    }

    fn wrote(&mut self, step: u64, text: String) {
        let at = (self.open.iter()).position(|open| open.step == step && open.ended.is_none());
        let at = match at {
            Some(at) if text.starts_with(&self.open[at].text) => at,
            // Begun again.
            Some(at) => {
                self.live.take_back(self.open.remove(at).number);
                self.opens(step)
            }
            None if text.is_empty() => return,
            None => self.opens(step),
        };
        let open = &mut self.open[at];
        self.live.write(open.number, &text, true);
        open.text = text;
    }

    fn opens(&mut self, step: u64) -> usize {
        self.next += 1;
        self.open.push(Step {
            step,
            number: self.next,
            text: String::new(),
            ended: None,
        });
        self.open.len() - 1
    }

    /// The transcript has a step as the row `id`.
    fn row(&mut self, id: &str, row: &Value) {
        let step = row["step_index"].as_u64();
        if self.found.as_ref().map(|(step, _)| *step) == step {
            self.passed = step;
        }
        let Some(at) = (self.open.iter()).position(|open| Some(open.step) == step) else {
            return;
        };
        let open = self.open.remove(at);
        let whole = row["content"].as_str().unwrap_or_default();
        if row["status"] != "DONE" || whole.is_empty() {
            return self.live.take_back(open.number);
        }
        if whole.starts_with(&open.text) {
            self.live.write(open.number, whole, true);
        }
        self.live.stored(open.number, &log::words_source(id, row));
    }

    /// How long until it is worth a look again.
    fn next(&self) -> Duration {
        match self.found.is_some() || !self.open.is_empty() {
            true => WRITING,
            false => QUIET,
        }
    }
}

/// The reply's step under way in agy's `database`, which is never written nor locked.
fn under_way(database: &Path) -> rusqlite::Result<Look> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(database, flags)?;
    connection.busy_timeout(BUSY)?;
    let found = connection
        .query_row(UNDER_WAY, [MAX_STEP], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })
        .optional()?;
    Ok(found.and_then(|(step, payload)| Some((step.try_into().ok()?, text(&payload)?))))
}

/// The text a reply's step has so far; `None` for a payload that doesn't fit.
fn text(payload: &[u8]) -> Option<String> {
    let reply = field(payload, REPLY)?.unwrap_or_default();
    let text = field(reply, TEXT)?.unwrap_or_default();
    Some(std::str::from_utf8(text).ok()?.to_owned())
}

/// The bytes that field `number` of a protobuf message has, if it has any; the outer `None` where
/// `message` is none.
fn field(mut message: &[u8], number: u64) -> Option<Option<&[u8]>> {
    let mut found = None;
    while !message.is_empty() {
        let key = varint(&mut message)?;
        let length = match key & 7 {
            0 => {
                varint(&mut message)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(varint(&mut message)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let (value, rest) = message.split_at_checked(length)?;
        message = rest;
        if key == number << 3 | 2 {
            found = Some(value);
        }
    }
    Some(found)
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use vendetta_harness::{fallback_id, hash_bytes, live::LiveBlock};

    const ID: &str = "0193c1a2-0000-4000-8000-000000000001";

    /// A conversation as agy keeps one, its database's log held open.
    struct Agy {
        data: tempfile::TempDir,
        database: Connection,
        transcript: Vec<u8>,
    }

    fn bytes(number: u8, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for mut part in [u64::from(number) << 3 | 2, value.len() as u64] {
            while part > 127 {
                out.push(part as u8 | 128);
                part >>= 7;
            }
            out.push(part as u8);
        }
        out.extend(value);
        out
    }

    fn payload(text: &str, thinking: &str) -> Vec<u8> {
        let mut reply = bytes(1, text.as_bytes());
        reply.extend(bytes(3, thinking.as_bytes()));
        // A number and a fixed one beside it, as others are.
        let mut payload = vec![8, 150, 1, 0x4d, 1, 2, 3, 4];
        payload.extend(bytes(20, &reply));
        payload
    }

    impl Agy {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            std::fs::create_dir(data.path().join("conversations")).unwrap();
            let logs = crate::transcript(data.path(), ID);
            std::fs::create_dir_all(logs.parent().unwrap()).unwrap();
            std::fs::write(logs, "").unwrap();
            let path = data.path().join(format!("conversations/{ID}.db"));
            let database = Connection::open(path).unwrap();
            database
                .execute_batch(
                    "PRAGMA journal_mode = WAL;
                     CREATE TABLE `steps` (`idx` integer, `step_type` integer NOT NULL DEFAULT 0,
                       `status` integer NOT NULL DEFAULT 0, `step_payload` blob,
                       `step_format` integer NOT NULL DEFAULT 0, PRIMARY KEY (`idx`));",
                )
                .unwrap();
            Self {
                data,
                database,
                transcript: Vec::new(),
            }
        }

        fn step(&self, step: u64, status: u8, payload: &[u8]) {
            let sql = "INSERT INTO steps (idx, step_type, status, step_payload)
                VALUES (?1, 15, ?2, ?3)
                ON CONFLICT (idx) DO UPDATE SET status = ?2, step_payload = ?3";
            (self.database)
                .execute(sql, rusqlite::params![step as i64, status, payload])
                .unwrap();
        }

        fn writes(&self, step: u64, text: &str) {
            self.step(step, 8, &payload(text, ""));
        }

        /// A step ends, and its row comes. The name of its words.
        fn ends(&mut self, step: u64, status: &str, text: &str, thinking: &str) -> String {
            self.step(step, 3, &payload(text, thinking));
            let row = serde_json::json!({
                "step_index": step, "type": "PLANNER_RESPONSE", "status": status,
                "content": text, "thinking": thinking,
            });
            let line = format!("{row}\n");
            let id = fallback_id(
                "agy",
                self.transcript.len() as u64,
                hash_bytes(line.as_bytes()),
            );
            self.transcript.write_all(line.as_bytes()).unwrap();
            std::fs::write(crate::transcript(self.data.path(), ID), &self.transcript).unwrap();
            log::words_source(&id, &row)
        }

        fn read_along(&self) -> Writing {
            Writing::new(self.data.path(), ID).unwrap()
        }
    }

    /// What one who read up to `cursor` hears now.
    fn hears(writing: &mut Writing, cursor: &mut Option<String>) -> Vec<LiveBlock> {
        writing.look(Instant::now());
        let answer = writing.live.read(cursor.as_deref());
        assert!(!answer.reset);
        *cursor = Some(answer.cursor);
        answer.blocks
    }

    fn said(blocks: &[LiveBlock]) -> Vec<(u64, &str, Option<&str>, bool)> {
        (blocks.iter())
            .map(|block| (block.at, &*block.text, block.source.as_deref(), block.gone))
            .collect()
    }

    #[test]
    fn a_step_is_told_as_it_grows_and_becomes_its_row() {
        let mut agy = Agy::new();
        let (mut writing, mut cursor) = (agy.read_along(), None);
        assert!(hears(&mut writing, &mut cursor).is_empty());
        agy.step(4, 8, &payload("", "Hm."));
        assert!(hears(&mut writing, &mut cursor).is_empty(), "its thoughts");
        agy.writes(4, "Héllo");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(0, "Héllo", None, false)]);
        assert!(hears(&mut writing, &mut cursor).is_empty());
        agy.writes(4, "Héllo wor");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(6, " wor", None, false)]);
        // The rest comes with the row, and the next step at once.
        let source = agy.ends(4, "DONE", "Héllo world", "Hm.");
        assert!(source.ends_with("/1"));
        agy.writes(6, "Next");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(
            said(&heard),
            [(10, "ld", Some(&*source), false), (0, "Next", None, false)]
        );
    }

    #[test]
    fn a_step_begun_before_anybody_read_is_left_to_its_row_and_the_next_is_told() {
        let mut agy = Agy::new();
        agy.writes(2, "Half");
        let (mut writing, mut cursor) = (agy.read_along(), None);
        agy.writes(2, "Half of it");
        assert!(hears(&mut writing, &mut cursor).is_empty());
        agy.ends(2, "DONE", "Half of it.", "");
        assert!(hears(&mut writing, &mut cursor).is_empty());
        // After a `/rewind` its number comes again.
        agy.writes(2, "Anew");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(0, "Anew", None, false)]);
        let source = agy.ends(2, "DONE", "Anew", "");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(4, "", Some(&*source), false)]);
        agy.writes(2, "Again");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(0, "Again", None, false)]);
    }

    #[test]
    fn what_became_no_part_of_the_reply_is_taken_back() {
        let mut agy = Agy::new();
        let (mut writing, mut cursor) = (agy.read_along(), None);
        agy.writes(1, "Stopped");
        hears(&mut writing, &mut cursor);
        agy.ends(1, "CANCELED", "Stopped", "");
        assert!(hears(&mut writing, &mut cursor)[0].gone);
        // Written anew under its number.
        agy.writes(3, "One way");
        hears(&mut writing, &mut cursor);
        agy.writes(3, "Another");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(
            said(&heard),
            [(0, "", None, true), (0, "Another", None, false)]
        );
        // Gone from the database, and no row comes.
        agy.database.execute("DELETE FROM steps", []).unwrap();
        assert!(hears(&mut writing, &mut cursor).is_empty());
        writing.look(Instant::now() + ROW);
        assert!(hears(&mut writing, &mut cursor)[0].gone);
    }

    /// Another format, or a database agy has not open, tells nothing, and fails nothing.
    #[test]
    fn what_does_not_fit_is_no_text() {
        let agy = Agy::new();
        let (mut writing, mut cursor) = (agy.read_along(), None);
        for payload in [
            &[0xff; 12][..],
            b"\xa2\x01\x7fshort",
            b"\xa2\x01\x03\x0a\x01\xff",
        ] {
            assert_eq!(text(payload), None);
            agy.step(1, 8, payload);
            assert!(hears(&mut writing, &mut cursor).is_empty());
        }
        agy.database
            .execute_batch("ALTER TABLE steps RENAME TO turns")
            .unwrap();
        assert!(hears(&mut writing, &mut cursor).is_empty());
        drop(agy.database);
        let folder = agy.data.path().join("conversations");
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "closed");
        assert!(hears(&mut writing, &mut cursor).is_empty());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "read");
    }

    /// agy writes on while its database is read, and a read never waits for it.
    #[test]
    fn a_write_of_agys_under_way_holds_no_read_up() {
        let agy = Agy::new();
        let (mut writing, mut cursor) = (agy.read_along(), None);
        agy.writes(1, "One");
        agy.database.execute_batch("BEGIN IMMEDIATE").unwrap();
        agy.writes(1, "One two");
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(0, "One", None, false)]);
        agy.database.execute_batch("COMMIT").unwrap();
        let heard = hears(&mut writing, &mut cursor);
        assert_eq!(said(&heard), [(3, " two", None, false)]);
    }
}
