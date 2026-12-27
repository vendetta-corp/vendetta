//! UniFFI exports of the message log's book (`log.rs`); requests, answers, chats and rows go as
//! the wire's JSON.
use crate::log::{Changed, LogBook};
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

/// A computer whose log the server can't read now.
#[derive(uniffi::Record)]
pub struct KitLogUnreadable {
    pub worker: String,
    pub name: Option<String>,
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
    pub jumped: bool,
}

/// What the attachment IDs of a chat's files start with: a deleted one's go by it.
#[uniffi::export]
pub fn log_blobs_of(worker: &str, chat: &str) -> String {
    crate::log_view::blobs_of(worker, chat)
}

/// The chats read from the message log (`log::LogBook`).
#[derive(uniffi::Object)]
pub struct KitLogBook(Mutex<LogBook>);

impl KitLogBook {
    fn book(&self) -> MutexGuard<'_, LogBook> {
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

    /// A request was refused or lost.
    pub fn failed(&self, id: &str) -> KitLogChanged {
        self.book().failed(id).into()
    }

    /// Every kept chat, the last active first, as JSON.
    pub fn kept(&self) -> String {
        json(&self.book().kept())
    }

    /// The computers whose log can't be read now.
    pub fn unreadable(&self) -> Vec<KitLogUnreadable> {
        let unreadable = self.book().unreadable().into_iter();
        unreadable
            .map(|of| KitLogUnreadable {
                worker: of.worker,
                name: of.name,
            })
            .collect()
    }

    /// A chat's rows in order, as JSON wire `LogRow`s.
    pub fn rows(&self, worker: &str, chat: &str) -> String {
        json(&self.book().rows(worker, chat))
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
