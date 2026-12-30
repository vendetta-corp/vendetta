//! agy's own folders, and its conversation index (`antigravity-cli/conversation_summaries.db`,
//! SQLite in WAL mode, written as each turn ends): each conversation's workspace and title, read
//! read-only and again only when the database or its log changed.

use rusqlite::{OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};

/// The index, under an `antigravity-cli` folder.
pub const INDEX: &str = "conversation_summaries.db";

/// The index's write-ahead log, where agy's writes land before a checkpoint.
pub const INDEX_LOG: &str = "conversation_summaries.db-wal";

/// The longest a read waits on agy's lock.
const BUSY: Duration = Duration::from_millis(200);

/// Where a check's stand-in agy keeps its `.gemini`: the owner's own is never written by one.
const TEST_HOME: &str = "VENDETTA_TEST_AGY_HOME";

/// `~/.gemini`, agy's folder.
pub fn gemini_home(home: Option<&Path>) -> Option<PathBuf> {
    if let Some(home) = std::env::var_os(TEST_HOME).filter(|home| !home.is_empty()) {
        return Some(PathBuf::from(home).join(".gemini"));
    }
    let home = match home {
        Some(home) => home.to_owned(),
        None => PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME")?),
    };
    Some(home.join(".gemini"))
}

/// `~/.gemini/antigravity-cli`, the CLI's data: settings, conversations, and logs.
pub fn data_dir(home: Option<&Path>) -> Option<PathBuf> {
    Some(gemini_home(home)?.join("antigravity-cli"))
}

/// The files whose change may change an entry: the index and its log.
pub fn files(data: &Path) -> Vec<PathBuf> {
    vec![data.join(INDEX), data.join(INDEX_LOG)]
}

/// One conversation as the index has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    /// Its first workspace folder, absolute.
    pub cwd: Option<String>,
    pub title: Option<String>,
}

type Stamp = Option<(u64, SystemTime)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

/// Entries read while the index and its log stayed as stamped.
struct Cached {
    data: PathBuf,
    stamps: Vec<Stamp>,
    entries: HashMap<String, Entry>,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

/// Conversation `id` as the index at `data` (an `antigravity-cli` folder) has it.
pub fn entry(data: &Path, id: &str) -> Option<Entry> {
    let stamps: Vec<Stamp> = files(data).iter().map(|path| stamp(path)).collect();
    stamps[0]?;
    let mut cache = CACHE.lock().unwrap_or_else(|poison| poison.into_inner());
    if !cache
        .as_ref()
        .is_some_and(|cached| cached.data == data && cached.stamps == stamps)
    {
        *cache = Some(Cached {
            data: data.to_owned(),
            stamps,
            entries: HashMap::new(),
        });
    }
    let entries = &mut cache.as_mut()?.entries;
    if let Some(entry) = entries.get(id) {
        return Some(entry.clone());
    }
    // Not kept when absent or unreadable: agy may hold its lock past `BUSY`.
    let entry = read(&data.join(INDEX), id).ok().flatten()?;
    entries.insert(id.to_owned(), entry.clone());
    Some(entry)
}

/// Conversation `id`'s row of the index at `path`, read without ever writing:
/// a read-only connection waits at most [`BUSY`] on agy's lock.
pub fn read(path: &Path, id: &str) -> rusqlite::Result<Option<Entry>> {
    let connection = rusqlite::Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(BUSY)?;
    connection
        .query_row(
            "SELECT title, workspace_uris FROM conversation_summaries WHERE conversation_id = ?1",
            [id],
            |row| {
                let title: Option<String> = row.get(0)?;
                let workspaces: Option<String> = row.get(1)?;
                Ok(Entry {
                    cwd: workspaces.as_deref().and_then(first_workspace),
                    title: title.as_deref().and_then(clean_title),
                })
            },
        )
        .optional()
}

/// All that the index at `path` says of conversation `id`, by column; bytes as base64.
pub fn row(path: &Path, id: &str) -> rusqlite::Result<Option<Vec<(String, Value)>>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use rusqlite::types::ValueRef;
    let connection = rusqlite::Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(BUSY)?;
    let mut asked =
        connection.prepare("SELECT * FROM conversation_summaries WHERE conversation_id = ?1")?;
    let names: Vec<String> = asked.column_names().map(str::to_owned).collect();
    asked
        .query_row([id], |row| {
            let columns = names.into_iter().enumerate().map(|(at, name)| {
                let value = match row.get_ref(at)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(number) => number.into(),
                    ValueRef::Real(number) => number.into(),
                    ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
                    ValueRef::Blob(bytes) => STANDARD.encode(bytes).into(),
                };
                Ok((name, value))
            });
            columns.collect()
        })
        .optional()
}

/// The first folder of a JSON list of `file://` URIs.
fn first_workspace(uris: &str) -> Option<String> {
    serde_json::from_str::<Value>(uris).ok()?[0]
        .as_str()
        .and_then(file_path)
}

fn clean_title(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty() && !title.chars().any(char::is_control))
        .then(|| title.chars().take(200).collect())
}

/// The absolute path of a `file://` URI, percent-decoded.
pub fn file_path(uri: &str) -> Option<String> {
    let path = uri.strip_prefix("file://")?;
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    (path.starts_with('/') && !path.chars().any(char::is_control)).then_some(path)
}

/// An index as agy lays it out, its log kept open by `writer` as agy keeps it.
#[cfg(test)]
pub fn fixture(data: &Path) -> rusqlite::Connection {
    std::fs::create_dir_all(data).unwrap();
    let writer = rusqlite::Connection::open(data.join(INDEX)).unwrap();
    writer
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE `conversation_summaries` (`conversation_id` text, `title` text NOT NULL DEFAULT \"\",
               `preview` text NOT NULL DEFAULT \"\", `step_count` integer NOT NULL DEFAULT 0,
               `last_modified_time` datetime NOT NULL, `workspace_uris` text NOT NULL,
               PRIMARY KEY (`conversation_id`));",
        )
        .unwrap();
    writer
}

/// Writes conversation `id`'s row into a [`fixture`] index.
#[cfg(test)]
pub fn write(writer: &rusqlite::Connection, id: &str, title: &str, workspaces: &str) {
    writer
        .execute(
            "INSERT INTO conversation_summaries (conversation_id, title, last_modified_time, workspace_uris)
             VALUES (?1, ?2, '2026-12-13 18:28:55', ?3)
             ON CONFLICT (conversation_id) DO UPDATE SET title = ?2, workspace_uris = ?3",
            [id, title, workspaces],
        )
        .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaces_and_titles_come_from_the_index() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(entry(dir.path(), "a"), None, "no index");
        let writer = fixture(dir.path());
        write(&writer, "a", " Fix it ", r#"["file:///tmp/my%20repo"]"#);
        write(&writer, "b", "", "[]");
        let read = |id| read(&dir.path().join(INDEX), id).unwrap();
        let a = read("a").unwrap();
        assert_eq!(a.cwd.as_deref(), Some("/tmp/my repo"));
        assert_eq!(a.title.as_deref(), Some("Fix it"));
        assert_eq!(read("b"), Some(Entry::default()));
        assert_eq!(read("c"), None);
        assert_eq!(file_path("https://x"), None);
        assert_eq!(file_path("file://relative"), None);
    }

    /// agy writes into the log and holds the database open: a read sees the
    /// row written since the last one, and is read only.
    #[test]
    fn a_title_written_while_agy_runs_is_read_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let writer = fixture(dir.path());
        write(&writer, "a", "", "[]");
        assert_eq!(entry(dir.path(), "a").unwrap().title, None);
        write(&writer, "a", "Obscura Repository", r#"["file:///w"]"#);
        assert!(
            stamp(&dir.path().join(INDEX_LOG)).is_some(),
            "written into the log"
        );
        let entry = entry(dir.path(), "a").unwrap();
        assert_eq!(entry.title.as_deref(), Some("Obscura Repository"));
        assert_eq!(entry.cwd.as_deref(), Some("/w"));
        // Its own write lock held, agy is kept waiting by no reader of ours.
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(read(&dir.path().join(INDEX), "a").unwrap().is_some());
        writer.execute_batch("COMMIT").unwrap();
        let reader = rusqlite::Connection::open_with_flags(
            dir.path().join(INDEX),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert!(
            reader
                .execute_batch("DELETE FROM conversation_summaries")
                .is_err()
        );
    }

    /// A file that is no database, or one locked past [`BUSY`] by a
    /// rollback-journal writer, reads as no entry, and is read again next time.
    #[test]
    fn an_unreadable_index_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(INDEX), "not a database").unwrap();
        assert_eq!(entry(dir.path(), "a"), None);

        let locked = tempfile::tempdir().unwrap();
        let writer = rusqlite::Connection::open(locked.path().join(INDEX)).unwrap();
        writer
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id text, title text, workspace_uris text);
                 INSERT INTO conversation_summaries VALUES ('a', 'Named', '[]');
                 BEGIN EXCLUSIVE;",
            )
            .unwrap();
        let started = std::time::Instant::now();
        assert_eq!(entry(locked.path(), "a"), None);
        assert!(started.elapsed() < Duration::from_secs(2));
        writer.execute_batch("COMMIT").unwrap();
        assert_eq!(
            entry(locked.path(), "a").unwrap().title.as_deref(),
            Some("Named")
        );
    }
}
