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
use vendetta_message_log::{Copied, Kept, Kind, Log, News, Page, Position, Row};
use vendetta_protocol::rpc::chat_log::{
    ChatLog, ChatLogChanges, ChatLogChats, ChatLogFile, ChatLogPage, ChatLogs, LogChanges, LogChat,
    LogChats, LogComputer, LogFile, LogFilePart, LogPage, LogPlace, LogRow,
};

const CHATS: usize = 500;
const ROWS: usize = 50;
const MOST_ROWS: usize = 200;
/// What the rows of one answer say at most, but for a longer one alone.
const BYTES: usize = 256 * 1024;
const OPEN: usize = 32;
const FILE: u64 = 512 * 1024;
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
            serde_json::to_value(chats(source.kept()?, &asked))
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
                    chats: news.chats.into_iter().map(chat).collect(),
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

fn chats(mut kept: Vec<Kept>, asked: &ChatLogChats) -> LogChats {
    let order = |kept: &Kept| (kept.at_ms, kept.chat.id.clone());
    if let Some(after) = &asked.after {
        kept.retain(|kept| order(kept) < *after);
    }
    kept.sort_by_cached_key(|kept| std::cmp::Reverse(order(kept)));
    let limit = asked.limit.unwrap_or(CHATS).clamp(1, CHATS);
    let more = kept.len() > limit;
    kept.truncate(limit);
    LogChats {
        chats: kept.into_iter().map(chat).collect(),
        more,
    }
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
        .map(|session| vendetta_protocol::conversation_key("", &chat.harness, 0, "", &session));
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
