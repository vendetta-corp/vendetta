//! UniFFI exports of the message log's book (`log.rs`); requests, answers, chats and rows go as
//! the wire's JSON.
use crate::{
    ffi_chat::{KitChatRows, KitRowsOptions, kit_rows},
    log::{Changed, LogBook},
    log_view,
};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex, MutexGuard},
};

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// One `log` request to send, its `args` JSON.
#[derive(uniffi::Record)]
pub struct KitLogAsk {
    pub id: String,
    pub action: String,
    pub args: String,
}

/// A chat of a computer.
#[derive(uniffi::Record)]
pub struct KitLogName {
    pub worker: String,
    pub chat: String,
}

/// What an answer changed: the list of chats and the unreadable computers, and the rows or standing of these.
#[derive(uniffi::Record)]
pub struct KitLogChanged {
    pub list: bool,
    pub chats: Vec<KitLogName>,
    /// Deleted, held here or not: their files the app keeps go too (`log_blobs_of`).
    pub gone: Vec<KitLogName>,
    /// Something was refused: call `again` after so long.
    pub again_ms: Option<u32>,
    /// What the reader is told in passing.
    pub say: Option<String>,
}

impl From<Changed> for KitLogChanged {
    fn from(changed: Changed) -> Self {
        let names = |chats: BTreeSet<(String, String)>| {
            let named = chats.into_iter();
            named
                .map(|(worker, chat)| KitLogName { worker, chat })
                .collect()
        };
        Self {
            list: changed.list,
            again_ms: changed.again_ms,
            say: changed.say.map(str::to_owned),
            chats: names(changed.chats),
            gone: names(changed.gone),
        }
    }
}

/// How a chat stands (`log::Stand`).
#[derive(uniffi::Record)]
pub struct KitLogStand {
    pub read: bool,
    pub more: bool,
    pub catching_up: bool,
    pub as_of: Option<i64>,
    pub failed: bool,
    pub gone: bool,
    pub jumped: u32,
}

/// When a chat's oldest and newest rows here were said.
#[derive(uniffi::Record)]
pub struct KitLogSpan {
    pub oldest: i64,
    pub newest: i64,
}

/// The computer, chat, hash and type of a stored file.
#[derive(uniffi::Record)]
pub struct KitLogFile {
    pub worker: String,
    pub chat: String,
    pub hash: String,
    pub mime: String,
}

/// The stored file an attachment ID names; none for any other's.
#[uniffi::export]
pub fn log_file_of(blob: &str) -> Option<KitLogFile> {
    let [worker, chat, hash, mime] = log_view::file_of(blob)?.map(str::to_owned);
    Some(KitLogFile {
        worker,
        chat,
        hash,
        mime,
    })
}

/// Whether a person shares what `worker` names: nothing of it is kept on the device.
#[uniffi::export]
pub fn log_is_shared(worker: &str) -> bool {
    vendetta_app_wire::shared_by(worker).is_some()
}

/// What the attachment IDs of a chat's files start with: a deleted one's go by it.
#[uniffi::export]
pub fn log_blobs_of(worker: &str, chat: &str) -> String {
    log_view::blobs_of(worker, chat)
}

/// The chats read from the message log (`log::LogBook`).
#[derive(uniffi::Object)]
pub struct KitLogBook(Mutex<LogBook>);

impl KitLogBook {
    pub(crate) fn book(&self) -> MutexGuard<'_, LogBook> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

#[uniffi::export]
impl KitLogBook {
    /// `saved`: what `saved` gave before, else empty.
    #[uniffi::constructor]
    pub fn new(saved: &str) -> Arc<Self> {
        Arc::new(Self(Mutex::new(LogBook::restored(saved))))
    }

    pub fn saved(&self) -> String {
        self.book().saved()
    }

    /// A connection opened.
    pub fn connected(&self) {
        self.book().connected();
    }

    /// It ended.
    pub fn disconnected(&self) {
        self.book().disconnected();
    }

    /// The `log` event, with its `worker`.
    pub fn told(&self, worker: Option<String>) {
        self.book().told(worker.as_deref());
    }

    /// Computers came or went.
    pub fn refresh(&self) {
        self.book().refresh();
    }

    /// `again_ms` after a refusal: what was refused goes again.
    pub fn again(&self) {
        self.book().again();
    }

    pub fn open(&self, worker: &str, chat: &str) {
        self.book().open(worker, chat);
    }

    pub fn close(&self, worker: &str, chat: &str) {
        self.book().close(worker, chat);
    }

    /// The top of a chat's rows was reached.
    pub fn older(&self, worker: &str, chat: &str) {
        self.book().older(worker, chat);
    }

    pub fn delete_chat(&self, worker: &str, chat: &str) {
        self.book().delete(worker, chat);
    }

    /// The requests to send now.
    pub fn asks(&self) -> Vec<KitLogAsk> {
        let asks = self.book().asks().into_iter();
        asks.map(|ask| KitLogAsk {
            id: ask.id,
            action: ask.action.into(),
            args: json(&ask.args),
        })
        .collect()
    }

    /// Takes a `log_result`'s `value`.
    pub fn answered(&self, id: &str, value: &str) -> KitLogChanged {
        self.book().answered(id, value).into()
    }

    /// A request was refused or lost: `why`, none where the connection ended.
    pub fn failed(&self, id: &str, why: Option<String>) -> KitLogChanged {
        self.book().failed(id, why.as_deref()).into()
    }

    /// The chats `query` finds, all for an empty one, and what is said of them: a
    /// `log_says::List` as JSON.
    pub fn list(&self, query: &str, online: bool) -> String {
        json(&self.book().list(query, online))
    }

    /// When a chat's oldest and newest rows here were said; none without any.
    pub fn span(&self, worker: &str, chat: &str) -> Option<KitLogSpan> {
        let (oldest, newest) = self.book().span(worker, chat)?;
        Some(KitLogSpan { oldest, newest })
    }

    /// What a chat draws, over all its rows here: `options.rows` and `running` say nothing.
    pub fn draw(&self, worker: &str, chat: &str, mut options: KitRowsOptions) -> KitChatRows {
        let starts = std::mem::take(&mut options.day_starts);
        (options.rows, options.running) = (u32::MAX, false);
        let book = self.book();
        let (list, drawn, lines) =
            log_view::draw(worker, &book.rows(worker, chat), &options.into());
        kit_rows(&list, &starts, drawn, lines, None)
    }

    /// What a chat says beside its messages, as JSON (`log_says::Says`); `empty`: it draws none.
    /// `moment`: its `as_of`, as the app writes a time.
    pub fn says(
        &self,
        worker: &str,
        chat: &str,
        online: bool,
        empty: bool,
        moment: &str,
    ) -> String {
        json(&self.book().says(worker, chat, online, empty, moment))
    }

    pub fn stand(&self, worker: &str, chat: &str) -> KitLogStand {
        let stand = self.book().stand(worker, chat);
        KitLogStand {
            read: stand.read,
            more: stand.more,
            catching_up: stand.catching_up,
            as_of: stand.as_of,
            failed: stand.failed,
            gone: stand.gone,
            jumped: stand.jumped,
        }
    }
}
