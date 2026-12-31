//! The `chat_log*` methods' answers, from a computer's log or its copy. Limits keep each answer
//! small enough for a phone; what is left out is asked for next.

use super::{
    copier, inbox,
    part::DECISION,
    shared::{self, Shares},
};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex, MutexGuard, TryLockError},
    time::{Duration, Instant},
};
pub use vendetta_message_log::Position;
use vendetta_message_log::{Copied, Error, Kept, Kind, Log, News, Page, Row};
use vendetta_protocol::rpc::chat_log::{
    ChatLog, ChatLogChanges, ChatLogChats, ChatLogFile, ChatLogPage, ChatLogRow, ChatLogs,
    LogChanges, LogChat, LogChats, LogComputer, LogFile, LogFilePart, LogPage, LogPlace, LogRow,
    OneLogRow, WITHHELD,
};
use vendetta_protocol::rpc::group_chats::HARNESS as GROUP;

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
    /// The coordinator's own, of the groups it keeps.
    Keeper(&'a Log),
    /// This worker's own, for a person: of the conversations they may read, and of each row what
    /// [`shared::row`] leaves. Its places have the word ([`Shares::given`]) in their epochs: one from
    /// before the shares changed is none of this log's, so its chats are read anew.
    Shared(&'a Log, &'a dyn Shares, String),
}

macro_rules! of {
    ($source:expr, $log:ident => $read:expr) => {
        match $source {
            Self::Own($log) => $read,
            Self::Copy($log) => $read,
            Self::Keeper($log) => $read,
            Self::Shared($log, ..) => $read,
        }
    };
}

impl<'a> Source<'a> {
    /// The word is taken before anything is read: what changes meanwhile has another.
    fn shared(log: &'a Log, shares: &'a dyn Shares) -> Self {
        Self::Shared(log, shares, format!("-{}", shares.given()))
    }

    pub fn place(&self) -> vendetta_message_log::Result<Option<LogPlace>> {
        let at = match self {
            Self::Own(log) | Self::Keeper(log) | Self::Shared(log, ..) => Some(log.position()?),
            Self::Copy(copy) => copy.position()?,
        };
        Ok(at.map(|at| place(self.told(at))))
    }

    /// A place of the log, as whoever asks has it.
    fn told(&self, mut at: Position) -> Position {
        if let Self::Shared(.., given) = self {
            at.epoch.push_str(given);
            at.before
                .iter_mut()
                .for_each(|(epoch, _)| epoch.push_str(given));
        }
        at
    }

    /// The place of the log that [`Self::told`] made `at` of; none for one of other shares.
    fn meant(&self, mut at: Position) -> Option<Position> {
        if let Self::Shared(.., given) = self {
            at.epoch = at.epoch.strip_suffix(given)?.to_owned();
            for (epoch, _) in &mut at.before {
                *epoch = epoch.strip_suffix(given)?.to_owned();
            }
        }
        Some(at)
    }

    /// How many logs its computer lost are read here with it.
    pub fn earlier(&self) -> vendetta_message_log::Result<u32> {
        match self {
            Self::Own(_) | Self::Keeper(_) | Self::Shared(..) => Ok(0),
            Self::Copy(copy) => copy.lost(),
        }
    }

    fn kept(&self) -> vendetta_message_log::Result<Vec<Kept>> {
        let mut kept = of!(self, log => log.kept())?;
        kept.retain(|kept| self.lets(&kept.chat.harness, kept.chat.conversation.as_deref()));
        Ok(kept)
    }

    /// Whether the conversation may be read here.
    fn lets(&self, harness: &str, conversation: Option<&str>) -> bool {
        // Beside its groups it has only what a worker brings of one that is not here yet.
        if let Self::Keeper(_) = self {
            return harness == GROUP;
        }
        // Its keeper alone lists a group, while groups are on.
        if harness == GROUP {
            return match self {
                Self::Own(_) => crate::agents::group_keeper::kept().is_some(),
                _ => false,
            };
        }
        let Self::Shared(_, shares, _) = self else {
            return true;
        };
        conversation
            .is_some_and(|session| shares.lets(&vendetta_protocol::logged_key(harness, session)))
    }

    /// Refuses a chat that may not be read here, and one there is none of, in the same words.
    fn check(&self, chat: &str) -> Result<()> {
        if let Self::Shared(log, ..) = self {
            let may = match log.chat(chat) {
                Ok(chat) => self.lets(&chat.harness, chat.conversation.as_deref()),
                Err(Error::NoChat | Error::Gone) => false,
                Err(error) => return Err(error.into()),
            };
            ensure!(may, "{}", shared::NOT_SHARED);
        }
        Ok(())
    }

    /// `row`, as whoever asks may see it.
    fn shown(&self, found: Row) -> LogRow {
        match self {
            Self::Shared(..) => shared::row(row(found)),
            _ => row(found),
        }
    }

    fn page(&self, asked: &ChatLogPage) -> Result<Page> {
        self.check(&asked.chat)?;
        let limit = asked.limit.unwrap_or(ROWS).clamp(1, MOST_ROWS);
        Ok(of!(self, log => log.read_page(&asked.chat, asked.before, limit, BYTES))?)
    }

    fn described(&self, kept: Kept) -> vendetta_message_log::Result<LogChat> {
        let is_shared = matches!(self, Self::Shared(..));
        let said = newest_said(|before| {
            let mut said = of!(self, log => log.said(&kept.chat.id, before, LOOK))?;
            if is_shared {
                said.iter_mut().for_each(shared::empty);
            }
            Ok(said)
        })?;
        let said = said.map(|mut said| {
            if let Some((end, _)) = said.text.char_indices().nth(SAID) {
                said.text.truncate(end);
            }
            self.shown(said)
        });
        let said = said.filter(|said| said.kind != WITHHELD);
        let mut chat = chat(kept);
        // How far it was read is its owner's.
        if is_shared {
            chat.read_n = 0;
            chat.title = chat.title.and_then(shared::title);
        }
        let queue = match self {
            Self::Shared(..) => Vec::new(),
            _ => inbox::queued(of!(self, log => log.open_messages(&chat.id))?),
        };
        let queue_only = said.is_none() && {
            let page = of!(self, log => log.read_page(&chat.id, None, MOST_ROWS, BYTES))?;
            let mut rows = page.rows.iter().chain(&page.waiting).peekable();
            rows.peek().is_some() && rows.all(|row| row.erased || inbox::is_queued(row))
        };
        Ok(LogChat {
            said,
            queue,
            queue_only,
            ..chat
        })
    }

    fn row(&self, asked: &ChatLogRow) -> Result<Option<Row>> {
        self.check(&asked.chat)?;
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

    /// What is new, and the ids of the chats that are gone; so is an open one that may not be read
    /// here, or no more.
    fn news(&self, after: Position, open: Vec<String>) -> Result<(News, Vec<String>)> {
        let Some(after) = self.meant(after) else {
            return Ok((News::Anew, Vec::new()));
        };
        let (open, mut gone): (Vec<_>, Vec<_>) =
            (open.into_iter()).partition(|chat| self.check(chat).is_ok());
        let mut news = of!(self, log => log.news(&after, &open, MOST_ROWS, BYTES))?;
        if let News::After(news) = &mut news {
            (news.chats)
                .retain(|kept| self.lets(&kept.chat.harness, kept.chat.conversation.as_deref()));
            let deleted = std::mem::take(&mut news.gone).into_iter().filter(|gone| {
                self.lets(
                    gone.harness.as_deref().unwrap_or_default(),
                    gone.conversation.as_deref(),
                )
            });
            for deleted in deleted {
                if !gone.contains(&deleted.chat) {
                    gone.push(deleted.chat);
                }
            }
        }
        Ok((news, gone))
    }

    fn file_part(&self, asked: &ChatLogFile) -> Result<Option<Vec<u8>>> {
        if let Self::Shared(log, ..) = self {
            let chat = asked.chat.as_deref().unwrap_or_default();
            self.check(chat)?;
            if !log.is_replys_picture(chat, &asked.hash)? {
                return Ok(None);
            }
        }
        Ok(of!(self, log => log.file_part(&asked.hash, asked.offset, FILE))?)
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
                    .map(|row| source.shown(row))
                    .collect(),
                more: page.more,
                at: place(source.told(page.at)),
            })
        }
        "chat_log_row" => {
            let asked: ChatLogRow = serde_json::from_value(params)?;
            serde_json::to_value(OneLogRow {
                row: source.row(&asked)?.map(|row| source.shown(row)),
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
            let (news, gone) = source.news(after, asked.open)?;
            serde_json::to_value(match news {
                News::Behind => LogChanges {
                    behind: true,
                    ..Default::default()
                },
                News::Anew => LogChanges {
                    anew: true,
                    ..Default::default()
                },
                News::After(news) => LogChanges {
                    rows: (news.rows.into_iter())
                        .map(|row| source.shown(row))
                        .collect(),
                    chats: (news.chats.into_iter())
                        .map(|kept| source.described(kept))
                        .collect::<vendetta_message_log::Result<_>>()?,
                    gone,
                    at: Some(place(source.told(news.at))),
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
        let ChatLog { people } = serde_json::from_value(params)?;
        return match people {
            true => Ok(serde_json::to_value(ChatLogs::default())?),
            false => computers(&source, id),
        };
    }
    let asked = worker(&params);
    ensure!(
        asked.is_empty() || asked == id,
        "This computer has its own message log alone"
    );
    answer(&source, method, params)
}

fn computers(source: &Source, worker: String) -> Result<Value> {
    Ok(serde_json::to_value(ChatLogs {
        computers: vec![LogComputer {
            worker,
            at: source.place()?,
            as_of_ms: None,
            failed: false,
            earlier: source.earlier()?,
        }],
    })?)
}

/// This worker's answer to a person, from its own log, by what `shares` says once the log is there.
pub fn shared(method: &str, params: Value, shares: &dyn Shares) -> Result<Value> {
    let log = copier::opened_log().context("The message log is not open")?;
    let log = wait(&log)?;
    let source = Source::shared(&log, shares);
    match method {
        "chat_log" => computers(&source, String::new()),
        _ => answer(&source, method, params),
    }
}

/// Whether a chat a person may read changed since `stood`, or which those are; it goes on to now.
pub fn shared_changed(stood: &mut Option<Position>, shares: &dyn Shares) -> Result<bool> {
    let log = copier::opened_log().context("The message log is not open")?;
    let log = wait(&log)?;
    let source = Source::shared(&log, shares);
    let Some(after) = stood.replace(source.told(log.position()?)) else {
        return Ok(true);
    };
    let (news, gone) = source.news(after, Vec::new())?;
    Ok(match news {
        News::After(news) => !news.chats.is_empty() || !gone.is_empty(),
        News::Behind | News::Anew => true,
    })
}

/// The log, for a reader, who waits a moment for it.
pub fn wait(log: &Arc<Mutex<Log>>) -> Result<MutexGuard<'_, Log>> {
    let until = Instant::now() + vendetta_protocol::scaled(WAIT);
    loop {
        match log.try_lock() {
            Ok(log) => return Ok(log),
            Err(TryLockError::Poisoned(poison)) => return Ok(poison.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        ensure!(
            Instant::now() < until,
            "{}: The message log is busy; try again in a moment",
            vendetta_protocol::LOG_BUSY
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
        queue: Vec::new(),
        queue_only: false,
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
            title: Some(format!(
                "{} TITLE",
                vendetta_protocol::prompt_lines::SECRETS
            )),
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

    /// Every conversation, or none.
    struct All(bool);

    impl Shares for All {
        fn lets(&self, _: &str) -> bool {
            self.0
        }

        fn given(&self) -> String {
            self.0.to_string()
        }
    }

    /// What a person is answered of the chat `c`, or of none.
    fn asked(log: &Log, may: bool, method: &str, params: Value) -> Result<Value> {
        answer(&Source::shared(log, &All(may)), method, params)
    }

    #[test]
    fn a_person_gets_what_is_said_in_a_shared_chat_and_only_the_places_of_the_rest() {
        use Kind::{Answer, Approval, File, Message, Notice, Question, Reply, Thinking, Tool};
        const MARK: &str = "MARKED-WORDS";
        let folder = tempfile::tempdir().unwrap();
        let of = |kind: &str, name: &str| {
            json!({"origin": {"kind": kind, "name": name, "conversation_key": MARK,
                "via": {"kind": "app", "name": "App", "more": MARK}}})
        };
        let call = json!({"input": {"command": MARK}, "line": "ls", "failed": true, "ended_ms": 7,
            "asked": MARK, "new": MARK});
        let told = format!("{} {MARK}", vendetta_protocol::prompt_lines::SECRETS);
        let update = format!("{}\n{MARK}", vendetta_protocol::prompt_lines::TEAM_UPDATE);
        let mut log = log(
            folder.path(),
            &[
                (Message, "Do it", of("person", "Ana")),
                (Reply, "On it", json!({"interim": true, "new": MARK})),
                (Thinking, "Hm", json!({"new": MARK})),
                (Tool, "Bash", call.clone()),
                (Question, "Ask", json!({"input": MARK, "asked": "Which?"})),
                (Answer, "That", Value::Null),
                (Approval, MARK, call),
                (
                    Notice,
                    MARK,
                    json!({"what": DECISION, "call": MARK, "allowed": true}),
                ),
                (Notice, MARK, json!({"what": MARK})),
                (File, MARK, json!({"new": MARK})),
                (Message, MARK, json!({"command": true})),
                (Message, MARK, json!({"unshown": true})),
                (Message, &told, of("worker", "Vendetta secrets")),
                (Message, &update, of("worker", "Team update")),
                (Message, MARK, of("worker", "Team change")),
            ],
        );
        let page = asked(&log, true, "chat_log_page", json!({"chat": "c"})).unwrap();
        let rows = page["rows"].as_array().unwrap();
        let said: Vec<_> = (rows.iter())
            .map(|row| (row["kind"].as_str().unwrap(), row["text"].as_str().unwrap()))
            .collect();
        let mut expected = vec![
            ("message", "Do it"),
            ("reply", "On it"),
            ("thinking", "Hm"),
            ("tool", "Bash"),
            ("question", "Ask"),
            ("answer", "That"),
        ];
        expected.resize(15, ("withheld", ""));
        assert_eq!(said, expected);
        // No hole, which an app would read again and again.
        let places: Vec<_> = rows.iter().map(|row| row["n"].as_i64().unwrap()).collect();
        assert_eq!(places, (1..=15).collect::<Vec<_>>());
        let sender =
            json!({"kind": "person", "name": "Ana", "via": {"kind": "app", "name": "App"}});
        assert_eq!(rows[0]["data"], json!({"origin": sender}));
        let ended = json!({"line": "ls", "failed": true, "ended_ms": 7});
        assert_eq!(rows[3]["data"], ended);
        assert_eq!(rows[4]["data"], json!({"asked": "Which?"}));
        // Pictures: of replies alone, and only by the chat that has them.
        let picture = |bytes: &[u8]| vendetta_message_log::NewFile {
            bytes: bytes.to_vec(),
            media_type: "image/png".into(),
        };
        let with = |id: &str, kind, bytes: &[u8]| Entry {
            source: Named {
                id: id.into(),
                part: 0,
            },
            kind,
            request: None,
            content: Content {
                at_ms: 20_000,
                files: vec![picture(bytes)],
                ..Content::default()
            },
        };
        let entries = [with("p", Message, b"theirs"), with("q", Reply, b"shown")];
        log.append("c", &entries, None).unwrap();
        let at = json!({"epoch": page["at"]["epoch"], "rev": 0, "seen": 0});
        let every = [
            ("chat_log_page", json!({"chat": "c"})),
            ("chat_log_chats", json!({})),
            ("chat_log_changes", json!({"after": at, "open": ["c"]})),
        ];
        for (method, params) in every {
            let answer = asked(&log, true, method, params.clone()).unwrap();
            assert!(
                !answer.to_string().contains(MARK),
                "{method}: a marked text crossed"
            );
            // The owner's own has it all.
            let mut params = params;
            if method == "chat_log_changes" {
                params["after"]["epoch"] = json!(log.position().unwrap().epoch);
            }
            let own = ask(&log, method, params);
            assert!(method == "chat_log_chats" || own.to_string().contains(MARK));
            if method != "chat_log_page" {
                assert_eq!(answer["chats"][0]["title"], Value::Null, "{method}");
                assert!(own["chats"][0]["title"].is_string());
            }
        }
        for key in 1..=17 {
            let row = asked(&log, true, "chat_log_row", json!({"chat": "c", "key": key}));
            assert!(!row.unwrap().to_string().contains(MARK), "row {key}");
        }
        let file = |chat: Value, bytes: &[u8]| {
            let params = json!({"chat": chat, "hash": vendetta_message_log::hash(bytes)});
            asked(&log, true, "chat_log_file", params)
        };
        assert!(file(json!("c"), b"shown").unwrap()["data"].is_string());
        assert!(file(json!("c"), b"theirs").unwrap()["data"].is_null());
        for chat in [Value::Null, json!("another")] {
            let refused = file(chat, b"shown").unwrap_err();
            assert_eq!(refused.to_string(), shared::NOT_SHARED);
        }
    }

    #[test]
    fn a_persons_list_says_what_the_owners_does_and_never_an_update() {
        use Kind::{Message, Reply};
        let update = format!("{}\nWORDS", vendetta_protocol::prompt_lines::TEAM_UPDATE);
        let from = json!({"origin": {"kind": "worker", "name": "Team update"}});
        let none = Value::Null;
        let said = [
            (Message, "Do it", none.clone()),
            (Reply, "Done", none.clone()),
            (Message, &*update, from.clone()),
            (Reply, "Noted", none),
            (Message, &*update, from),
        ];
        for (said, listed) in [
            (&said[..], json!("Done")),
            (&said[2..4], json!("Noted")),
            // Not answered yet.
            (&said[2..], Value::Null),
            (&said[4..], Value::Null),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let log = log(folder.path(), said);
            let chats = asked(&log, true, "chat_log_chats", json!({})).unwrap();
            assert_eq!(chats["chats"][0]["said"]["text"], listed);
        }
    }

    #[test]
    fn a_chat_that_is_not_shared_is_as_one_there_is_none_of() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = log(folder.path(), &[(Kind::Reply, "Done", Value::Null)]);
        for method in ["chat_log_page", "chat_log_row", "chat_log_file"] {
            let refused = |chat: &str| {
                let mut params = json!({"chat": chat});
                match method {
                    "chat_log_row" => params["key"] = json!(1),
                    "chat_log_file" => params["hash"] = json!("h"),
                    _ => {}
                }
                asked(&log, false, method, params).unwrap_err().to_string()
            };
            assert_eq!(refused("c"), shared::NOT_SHARED, "{method}");
            assert_eq!(refused("none"), shared::NOT_SHARED, "{method}");
        }
        let listed = asked(&log, false, "chat_log_chats", json!({})).unwrap();
        assert_eq!(listed, json!({"chats": [], "more": false}));
        let start = |log: &Log, may| {
            let at = Source::shared(log, &All(may)).place().unwrap().unwrap();
            json!({"epoch": at.epoch, "rev": 0, "seen": 0})
        };
        let news = |log: &Log, may, open: &[&str]| {
            let params = json!({"after": start(log, may), "open": open});
            asked(log, may, "chat_log_changes", params).unwrap()
        };
        // What was read before the shares changed is read anew: no change names what came or went.
        for may in [true, false] {
            let params = json!({"after": start(&log, !may), "open": []});
            let changes = asked(&log, may, "chat_log_changes", params).unwrap();
            assert_eq!(changes["anew"], true);
        }
        let none = news(&log, false, &["c", "none"]);
        // Read so far, and not to be read on: the same as one that was deleted.
        assert_eq!(
            (&none["rows"], &none["chats"], &none["gone"]),
            (&json!([]), &json!([]), &json!(["c", "none"]))
        );
        // A deleted one is told to who could read it alone.
        log.delete_chat("c").unwrap();
        assert_eq!(news(&log, false, &[])["gone"], json!([]));
        assert_eq!(news(&log, true, &[])["gone"], json!(["c"]));
    }

    #[test]
    fn a_message_its_agent_does_not_have_yet_is_its_senders_alone() {
        for (state, text) in [
            ("waiting", ""),
            ("given", ""),
            ("refused", ""),
            ("read", "Hi"),
        ] {
            let row = shared::row(LogRow {
                kind: "message".into(),
                state: Some(state.into()),
                request: Some("MARKED-WORDS".into()),
                source: Some("MARKED-WORDS".into()),
                text: "Hi".into(),
                ..LogRow::default()
            });
            let ids = (row.request, row.source);
            assert_eq!((&*row.text, ids), (text, (None, None)), "{state}");
        }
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
