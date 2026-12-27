//! The `chat_log*` methods' answers, from a computer's log or its copy. Limits keep each answer
//! small enough for a phone; what is left out is asked for next.

use super::{copier, part::DECISION};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};
use vendetta_message_log::{Copied, Error, Kept, Kind, Log, News, Page, Position, Row};
use vendetta_protocol::rpc::chat_log::{
    ChatLog, ChatLogChanges, ChatLogChats, ChatLogFile, ChatLogPage, ChatLogRow, ChatLogs,
    LogChanges, LogChat, LogChats, LogComputer, LogFile, LogFilePart, LogPage, LogPlace, LogRow,
    OneLogRow,
};

const CHATS: usize = 500;
const ROWS: usize = 50;
const MOST_ROWS: usize = 200;
/// What the rows of one answer say at most, but for a longer one alone.
const BYTES: usize = 256 * 1024;
const OPEN: usize = 32;
const FILE: u64 = 512 * 1024;
/// How much of a chat's newest message a list has.
const SAID: usize = 2000;
/// How far back that is looked for, past routine team updates: so many messages, a few at a time.
const LOOKED: usize = 200;
const LOOK: usize = 10;
/// How long a reader waits for the log, which deleting a long chat holds.
const WAIT: Duration = Duration::from_secs(5);

/// A log to read.
pub enum Source<'a> {
    Own(&'a Log),
    Copy(&'a Copied),
}

macro_rules! of {
    ($source:expr, $log:ident => $read:expr) => {
        match $source {
            Self::Own($log) => $read,
            Self::Copy($log) => $read,
        }
    };
}

impl Source<'_> {
    pub fn place(&self) -> vendetta_message_log::Result<Option<LogPlace>> {
        let at = match self {
            Self::Own(log) => Some(log.position()?),
            Self::Copy(copy) => copy.position()?,
        };
        Ok(at.map(place))
    }

    /// How many logs its computer lost are read here with it.
    pub fn earlier(&self) -> vendetta_message_log::Result<u32> {
        match self {
            Self::Own(_) => Ok(0),
            Self::Copy(copy) => copy.lost(),
        }
    }

    fn kept(&self) -> vendetta_message_log::Result<Vec<Kept>> {
        of!(self, log => log.kept())
    }

    fn page(&self, asked: &ChatLogPage) -> vendetta_message_log::Result<Page> {
        let limit = asked.limit.unwrap_or(ROWS).clamp(1, MOST_ROWS);
        of!(self, log => log.read_page(&asked.chat, asked.before, limit, BYTES))
    }

    fn described(&self, kept: Kept) -> vendetta_message_log::Result<LogChat> {
        let said = newest_said(|before| of!(self, log => log.said(&kept.chat.id, before, LOOK)))?;
        Ok(LogChat {
            said: said.map(|mut said| {
                if let Some((end, _)) = said.text.char_indices().nth(SAID) {
                    said.text.truncate(end);
                }
                row(said)
            }),
            ..chat(kept)
        })
    }

    fn row(&self, asked: &ChatLogRow) -> Result<Option<Row>> {
        let found = match (asked.key, asked.until_ms) {
            (Some(key), None) => of!(self, log => log.row(&asked.chat, key)),
            (None, Some(at_ms)) => of!(self, log => log.last_until(&asked.chat, at_ms)),
            _ => bail!("Name the row by key or until_ms"),
        };
        match found {
            // A chat that is gone has none.
            Err(Error::NoChat | Error::Gone) => Ok(None),
            found => Ok(found?),
        }
    }

    fn news(&self, after: &Position, open: &[String]) -> vendetta_message_log::Result<News> {
        of!(self, log => log.news(after, open, MOST_ROWS, BYTES))
    }

    fn file_part(&self, asked: &ChatLogFile) -> vendetta_message_log::Result<Option<Vec<u8>>> {
        of!(self, log => log.file_part(&asked.hash, asked.offset, FILE))
    }
}

/// The worker a `chat_log_*` call names.
pub fn worker(params: &Value) -> &str {
    params["worker"].as_str().unwrap_or_default()
}

/// Answers one of `chat_log_*` from `source`.
pub fn answer(source: &Source, method: &str, params: Value) -> Result<Value> {
    let answer = match method {
        "chat_log_chats" => {
            let asked: ChatLogChats = serde_json::from_value(params)?;
            let (kept, more) = chats(source.kept()?, &asked);
            let chats = kept.into_iter().map(|kept| source.described(kept));
            serde_json::to_value(LogChats {
                chats: chats.collect::<vendetta_message_log::Result<_>>()?,
                more,
            })
        }
        "chat_log_page" => {
            let asked: ChatLogPage = serde_json::from_value(params)?;
            let page = source.page(&asked)?;
            serde_json::to_value(LogPage {
                rows: (page.rows.into_iter().chain(page.waiting))
                    .map(row)
                    .collect(),
                more: page.more,
                at: place(page.at),
            })
        }
        "chat_log_row" => {
            let asked: ChatLogRow = serde_json::from_value(params)?;
            serde_json::to_value(OneLogRow {
                row: source.row(&asked)?.map(row),
            })
        }
        "chat_log_changes" => {
            let asked: ChatLogChanges = serde_json::from_value(params)?;
            ensure!(asked.open.len() <= OPEN, "At most {OPEN} open chats");
            let LogPlace {
                epoch,
                rev,
                seen,
                before,
            } = asked.after;
            let after = Position {
                epoch,
                rev,
                seen,
                before,
            };
            serde_json::to_value(match source.news(&after, &asked.open)? {
                News::Behind => LogChanges {
                    behind: true,
                    ..Default::default()
                },
                News::Anew => LogChanges {
                    anew: true,
                    ..Default::default()
                },
                News::After(news) => LogChanges {
                    rows: news.rows.into_iter().map(row).collect(),
                    chats: (news.chats.into_iter())
                        .map(|kept| source.described(kept))
                        .collect::<vendetta_message_log::Result<_>>()?,
                    gone: news.gone,
                    at: Some(place(news.at)),
                    more: news.more,
                    earlier: Some(source.earlier()?),
                    ..Default::default()
                },
            })
        }
        "chat_log_file" => {
            let asked: ChatLogFile = serde_json::from_value(params)?;
            let part = source.file_part(&asked)?;
            serde_json::to_value(LogFilePart {
                data: part.map(|part| STANDARD.encode(part)),
            })
        }
        _ => bail!("Unknown method {method}"),
    };
    Ok(answer?)
}

/// This worker's answer, from its own log.
pub fn own(method: &str, params: Value) -> Result<Value> {
    let id = vendetta_base::enrollment::worker_id().unwrap_or_default();
    let log = copier::opened_log().context("The message log is not open")?;
    let log = wait(&log)?;
    let source = Source::Own(&log);
    if method == "chat_log" {
        let ChatLog {} = serde_json::from_value(params)?;
        return Ok(serde_json::to_value(ChatLogs {
            computers: vec![LogComputer {
                worker: id,
                at: source.place()?,
                as_of_ms: None,
                failed: false,
                earlier: source.earlier()?,
            }],
        })?);
    }
    let asked = worker(&params);
    ensure!(
        asked.is_empty() || asked == id,
        "This computer has its own message log alone"
    );
    answer(&source, method, params)
}

fn wait(log: &Arc<Mutex<Log>>) -> Result<MutexGuard<'_, Log>> {
    let until = Instant::now() + vendetta_protocol::scaled(WAIT);
    loop {
        match log.try_lock() {
            Ok(log) => return Ok(log),
            Err(TryLockError::Poisoned(poison)) => return Ok(poison.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        ensure!(
            Instant::now() < until,
            "The message log is busy; try again in a moment"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn chats(mut kept: Vec<Kept>, asked: &ChatLogChats) -> (Vec<Kept>, bool) {
    let order = |kept: &Kept| (kept.at_ms, kept.chat.id.clone());
    if let Some(after) = &asked.after {
        kept.retain(|kept| order(kept) < *after);
    }
    kept.sort_by_cached_key(|kept| std::cmp::Reverse(order(kept)));
    let limit = asked.limit.unwrap_or(CHATS).clamp(1, CHATS);
    let more = kept.len() > limit;
    kept.truncate(limit);
    (kept, more)
}

/// The newest message a chat list says, of those `older` gives before a place, the newest first: a
/// team update and what its manager said to it leave the list as it was, as in the chat they fold.
fn newest_said(
    mut older: impl FnMut(Option<i64>) -> vendetta_message_log::Result<Vec<Row>>,
) -> vendetta_message_log::Result<Option<Row>> {
    // Said last at all; and in the turn looked at.
    let (mut last, mut turn): (Option<Row>, Option<Row>) = (None, None);
    let (mut before, mut looked) = (None, 0);
    while looked < LOOKED {
        let found = older(before)?;
        let more = found.len() == LOOK;
        looked += found.len();
        before = found.last().and_then(|row| row.n);
        for row in found {
            let data: Value = (row.data.as_deref())
                .and_then(|data| serde_json::from_str(data).ok())
                .unwrap_or_default();
            let shown = data["command"] != true && data["unshown"] != true;
            if !shown || row.text.trim().is_empty() && row.files.is_empty() {
                continue;
            }
            if row.kind == Kind::Reply {
                turn.get_or_insert(row);
                continue;
            }
            let origin = &data["origin"];
            if origin["kind"] != "worker" || origin["name"] != "Team update" {
                return Ok(turn.or(Some(row)));
            }
            last = last.or(turn.take()).or(Some(row));
        }
        if !more {
            // What no prompt was before is no update's.
            return Ok(turn.or(last));
        }
    }
    Ok(last.or(turn))
}

fn place(at: Position) -> LogPlace {
    LogPlace {
        epoch: at.epoch,
        rev: at.rev,
        seen: at.seen,
        before: at.before,
    }
}

fn chat(kept: Kept) -> LogChat {
    let chat = kept.chat;
    let conversation = chat
        .conversation
        .map(|session| vendetta_protocol::logged_key(&chat.harness, &session));
    LogChat {
        id: chat.id,
        harness: chat.harness,
        conversation,
        project: chat.project,
        title: chat.title,
        created_ms: chat.created_ms,
        n: kept.n,
        at_ms: kept.at_ms,
        read_n: chat.read_n,
        said: None,
    }
}

fn row(row: Row) -> LogRow {
    let data = row.data.and_then(|data| serde_json::from_str(&data).ok());
    let data: Option<Value> = data;
    let decides = (data.as_ref())
        .filter(|data| row.kind == Kind::Notice && data["what"] == DECISION)
        .map(|data| data["call"].as_str().unwrap_or_default().to_owned());
    LogRow {
        chat: row.chat,
        key: row.key,
        n: row.n,
        rev: row.rev,
        // One given to its agent is called by that from its start, whatever its record is.
        source: (decides.as_ref().map(|call| format!("{call}:{DECISION}")))
            .or_else(|| row.request.clone())
            .or_else(|| {
                row.source.map(|source| match row.kind {
                    Kind::Tool | Kind::Question | Kind::Approval => {
                        vendetta_harness::edits::key_of(&source.id)
                    }
                    _ => vendetta_harness::wire::row_source(&source.id, source.part),
                })
            }),
        kind: match decides {
            Some(_) => DECISION.into(),
            None => row.kind.as_str().into(),
        },
        state: row.state.map(|state| state.as_str().into()),
        why: row.why,
        at_ms: row.at_ms,
        about: row.about,
        request: row.request,
        erased: row.erased,
        text: row.text,
        data,
        files: (row.files.into_iter())
            .map(|file| LogFile {
                hash: file.hash,
                size: file.size,
                media_type: file.media_type,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vendetta_message_log::{Chat, Content, Entry, Room, Source as Named};

    /// A log of one chat `c`: what was said in it, each a second after the one before.
    fn log(folder: &std::path::Path, said: &[(Kind, &str, Value)]) -> Log {
        let room = Room {
            accept: 0,
            delete: 0,
        };
        let mut log = Log::open(folder, room).unwrap();
        log.put_chat(&Chat {
            id: "c".into(),
            home: "here".into(),
            term: 1,
            harness: "claude".into(),
            conversation: Some("s".into()),
            project: None,
            title: None,
            created_ms: 1,
            read_n: 0,
            muted: false,
            moved_from: None,
        })
        .unwrap();
        let entries = said
            .iter()
            .enumerate()
            .map(|(at, (kind, text, data))| Entry {
                source: Named {
                    id: at.to_string(),
                    part: 0,
                },
                kind: *kind,
                request: None,
                content: Content {
                    at_ms: 1000 * (at as i64 + 1),
                    text: (*text).into(),
                    data: (!data.is_null()).then(|| data.to_string()),
                    ..Content::default()
                },
            });
        log.append("c", &entries.collect::<Vec<_>>(), None).unwrap();
        log
    }

    fn ask(log: &Log, method: &str, params: Value) -> Value {
        answer(&Source::Own(log), method, params).unwrap()
    }

    #[test]
    fn a_chat_that_is_gone_has_no_row() {
        let folder = tempfile::tempdir().unwrap();
        let log = log(folder.path(), &[(Kind::Reply, "Done", Value::Null)]);
        for by in [json!({"key": 1}), json!({"until_ms": 5_000})] {
            let row = |chat: &str| {
                let mut asked = by.clone();
                asked["chat"] = json!(chat);
                ask(&log, "chat_log_row", asked)["row"].clone()
            };
            assert_eq!(
                (&row("c")["text"], row("gone")),
                (&json!("Done"), Value::Null)
            );
        }
    }

    #[test]
    fn a_list_says_the_newest_message_outside_routine_updates() {
        use Kind::{Message, Reply, Tool};
        let update = json!({"origin": {"kind": "worker", "name": "Team update"}});
        let of = |said: &[(Kind, &str, Value)]| {
            let folder = tempfile::tempdir().unwrap();
            let listed = ask(&log(folder.path(), said), "chat_log_chats", json!({}));
            let said = &listed["chats"][0]["said"];
            let text = said["text"].as_str().map(str::to_owned);
            (text.unwrap_or_default(), said["n"].as_i64())
        };
        let none = Value::Null;
        assert_eq!(of(&[]), (String::new(), None));
        let mut said = vec![
            (Message, "Do it", none.clone()),
            (Reply, "On it", json!({"interim": true})),
            (Reply, "Done", none.clone()),
            (Tool, "Bash", none.clone()),
            (Message, "/model", json!({"command": true})),
        ];
        assert_eq!(of(&said), ("Done".into(), Some(3)));
        for n in 0..30 {
            said.push((Message, "B finished", update.clone()));
            said.push((
                Reply,
                if n < 29 { "Noted" } else { "Noted last" },
                none.clone(),
            ));
        }
        assert_eq!(of(&said), ("Done".into(), Some(3)));
        // A chat of those alone says the last of them.
        assert_eq!(of(&said[5..]), ("Noted last".into(), Some(60)));
        let long = "é".repeat(3000);
        let mut said = said.clone();
        said.push((Message, &long, none));
        let (text, n) = of(&said);
        assert_eq!((text.chars().count(), n), (SAID, Some(66)));
    }

    #[test]
    fn one_row_is_read_by_its_key_or_as_the_last_said_by_a_time() {
        let folder = tempfile::tempdir().unwrap();
        let said = ["one", "two", "three"].map(|text| (Kind::Reply, text, Value::Null));
        let log = log(folder.path(), &said);
        let row = |which: Value| {
            let mut asked = json!({"chat": "c"});
            let which = which.as_object().unwrap().clone();
            asked.as_object_mut().unwrap().extend(which);
            let row = ask(&log, "chat_log_row", asked)["row"].take();
            row["text"].as_str().map(str::to_owned)
        };
        assert_eq!(row(json!({"key": 2})).as_deref(), Some("two"));
        assert_eq!(row(json!({"until_ms": 2999})).as_deref(), Some("two"));
        assert_eq!(row(json!({"until_ms": 999})), None);
        assert_eq!(row(json!({"key": 9})), None);
        for unclear in [
            json!({"chat": "c"}),
            json!({"chat": "c", "key": 1, "until_ms": 1}),
        ] {
            assert!(answer(&Source::Own(&log), "chat_log_row", unclear).is_err());
        }
    }
}
