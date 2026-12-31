//! What the engine needs of its process for one step of a group: rows of the message log, the
//! group's file, the clock and new ids. The calls it makes are gathered, and made after the step.

use std::{
    io::Read,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};
use vendetta_groups::{
    Call, Data, Draft, Failed, Group, Host, Kind, No, OWNER, Row, Source, Was, Words,
};
use vendetta_message_log as log;
use vendetta_message_log::{Content, Entry, Log, NewFile};

pub(crate) type SharedLog = Arc<Mutex<Log>>;

pub(crate) const KINDS: [log::Kind; 3] = [log::Kind::Message, log::Kind::Reply, log::Kind::Notice];

pub(crate) fn lock(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub(crate) struct Step<'a> {
    /// None while it is not open.
    pub log: Option<SharedLog>,
    /// The group's chat in it.
    pub chat: &'a str,
    pub file: &'a Path,
    /// What comes with the message that this step sends.
    pub files: Vec<NewFile>,
    pub calls: Vec<Call>,
    /// The replies written now, and what a person wrote.
    pub said: Vec<Data>,
    pub wrote: bool,
    pub saved: bool,
    /// Something of the keeper's own failed: the group is to be looked at again.
    pub failed: bool,
}

impl<'a> Step<'a> {
    pub fn new(log: Option<SharedLog>, chat: &'a str, file: &'a Path) -> Self {
        Self {
            log,
            chat,
            file,
            files: Vec::new(),
            calls: Vec::new(),
            said: Vec::new(),
            wrote: false,
            saved: false,
            failed: false,
        }
    }

    fn with<T>(&mut self, act: impl FnOnce(&mut Log, &str) -> log::Result<T>) -> Result<T, Failed> {
        let came = self.log.as_ref().map(|log| act(&mut lock(log), self.chat));
        // What failed is the log's to tell: its keeper does for every chat.
        came.and_then(Result::ok).ok_or_else(|| {
            self.failed = true;
            Failed
        })
    }
}

impl Step<'_> {
    /// Whether the log takes another message, or has this one of `from` already.
    pub fn has_room_for(&mut self, from: No, id: &str) -> Result<bool, Failed> {
        let source = source_of(&Source::send(from, id));
        self.with(|log, chat| Ok(log.has_room()? || log.find(chat, &source)?.is_some()))
    }
}

/// The log numbers a row's parts, and a reply's part has a name.
fn source_of(source: &Source) -> log::Source {
    let id = match source.part.as_str() {
        "" => source.id.clone(),
        part => format!("{}/{part}", source.id),
    };
    log::Source { id, part: 0 }
}

fn row_of(row: log::Row) -> Option<Row> {
    let data = row.data.as_deref();
    Some(Row {
        n: row.n?,
        at_ms: row.at_ms,
        text: Words(row.text),
        data: data
            .and_then(|data| serde_json::from_str(data).ok())
            .unwrap_or_default(),
    })
}

/// The key of the row `re` that another answers, as every client of the log finds it.
pub(crate) fn answered(log: &Log, chat: &str, re: Option<i64>) -> log::Result<Option<i64>> {
    let Some(re) = re else { return Ok(None) };
    let around = (re.saturating_sub(1), re.saturating_add(1));
    let row = log.between(chat, &KINDS, around, 1)?.pop();
    Ok(row.map(|row| row.key))
}

impl Host for Step<'_> {
    fn append(&mut self, row: &Draft) -> Result<i64, Failed> {
        let source = source_of(&row.source);
        let kind = match row.kind {
            Kind::Message => log::Kind::Message,
            Kind::Reply => log::Kind::Reply,
            Kind::Notice => log::Kind::Notice,
        };
        let files = match row.kind {
            Kind::Message => std::mem::take(&mut self.files),
            _ => Vec::new(),
        };
        let data = serde_json::to_string(&row.data).map_err(|_| Failed)?;
        let (n, new) = self.with(|log, chat| {
            if let Some(there) = log.find(chat, &source)? {
                return Ok((there.n, false));
            }
            // A reply waits in its member's log until there is room.
            if kind == log::Kind::Reply && !log.has_room()? {
                return Err(log::Error::DiskFull);
            }
            let about = answered(log, chat, row.data.re)?;
            let entry = Entry {
                source: source.clone(),
                kind,
                request: None,
                content: Content {
                    at_ms: row.at_ms,
                    text: row.text.0.clone(),
                    data: Some(data),
                    about,
                    files,
                    ..Content::default()
                },
            };
            log.append(chat, &[entry], None)?;
            Ok((log.find(chat, &source)?.and_then(|row| row.n), true))
        })?;
        self.wrote |= new;
        let by_person = row.kind == Kind::Message && row.data.from != Some(OWNER);
        let stopped = row.data.what == Some(Was::Stopped);
        if new && (row.kind == Kind::Reply || by_person || stopped) {
            self.said.push(row.data.clone());
        }
        n.ok_or_else(|| {
            self.failed = true;
            Failed
        })
    }

    fn find(&mut self, source: &Source) -> Result<Option<Row>, Failed> {
        let source = source_of(source);
        let found = self.with(|log, chat| log.find(chat, &source))?;
        Ok(found.and_then(row_of))
    }

    fn rows(&mut self, after: i64, upto: i64) -> Result<Vec<Row>, Failed> {
        let limit = usize::try_from(upto - after).unwrap_or(0);
        let rows = self.with(|log, chat| log.between(chat, &KINDS, (after, upto + 1), limit))?;
        Ok(rows.into_iter().filter_map(row_of).collect())
    }

    fn save(&mut self, file: &[u8]) -> Result<(), Failed> {
        vendetta_safe_fs::write_private(self.file, file).map_err(|error| {
            eprintln!("A group's file was not saved: {error}");
            self.failed = true;
            Failed
        })?;
        self.saved = true;
        Ok(())
    }

    fn call(&mut self, call: Call) {
        self.calls.push(call);
    }

    /// The apps are told once the step is done.
    fn changed(&mut self, _group: &Group, _since: i64) {}

    fn now_ms(&self) -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn new_id(&mut self) -> String {
        let mut bytes = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut random| random.read_exact(&mut bytes))
            .expect("the system gives random bytes");
        format!("{:016x}", u64::from_ne_bytes(bytes))
    }

    fn time(&self, at_ms: i64) -> String {
        chrono::DateTime::from_timestamp_millis(at_ms)
            .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default()
    }
}
