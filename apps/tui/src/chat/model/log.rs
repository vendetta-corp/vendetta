//! All chats: the chats read from the message log (docs/app-protocol.md, "The message log")
//! through the kit's `LogBook`. It asks only while the owner sees them, and keeps them in memory
//! alone.
use super::{Arrived, Changed, Model};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use vendetta_kit::log::LogBook;
use vendetta_kit::log_says::List;
use vendetta_kit::models::{Message, Sender};

/// A chat of the log: its computer's worker, and its ID there.
pub(crate) type Name = (String, String);

/// The most of a picture read for its preview.
const PICTURE: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Log {
    pub book: LogBook,
    /// In place of the list, and drawn in the last frame.
    pub shown: bool,
    pub seen: bool,
    pub query: String,
    pub selected: usize,
    /// The first chat of the list on screen.
    pub top: usize,
    /// The chats `query` finds; none until made, or once it may read otherwise.
    pub list: Option<List>,
    pub open: Option<Name>,
    /// What the open chat draws, as last drawn.
    pub messages: Vec<Message>,
    /// The newest message of the open chat when its end last showed.
    pub end: Option<String>,
    /// Older messages of the open chat were asked for.
    pub older: bool,
    /// When what was refused is asked for again.
    again: Option<Instant>,
    /// Pictures being read, by request: the blob, and its bytes so far.
    files: HashMap<String, (String, Vec<u8>)>,
}

impl Log {
    /// What `Model::chats` keeps the open chat's view under.
    pub(crate) fn key(&self) -> Option<String> {
        let (worker, chat) = self.open.as_ref()?;
        Some(format!("log:{worker}/{chat}"))
    }

    /// The open chat's title.
    fn title(&self) -> Option<String> {
        let (worker, chat) = self.open.as_ref()?;
        self.book.chat(worker, chat)?.chat.title
    }

    /// The open chat's messages after its end last showed, but the owner's own and what a turn says
    /// between its steps, which is not drawn.
    pub(crate) fn unread(&self) -> usize {
        let end = self.end.as_ref();
        let read = end.and_then(|end| self.messages.iter().rposition(|m| m.id == *end));
        let new = read.map_or(&[][..], |read| &self.messages[read + 1..]);
        let counts = |m: &&Message| m.from != Sender::Owner && m.responses.is_none();
        new.iter().filter(counts).count()
    }
}

impl Model {
    /// Sends what the book asks for, while the owner sees it.
    pub(crate) fn log_ask(&mut self) {
        if !self.log.shown || !self.log.seen || !self.online() {
            return;
        }
        for ask in self.log.book.asks() {
            self.outbox.push(
                json!({"type": "log", "request": ask.id, "action": ask.action, "args": ask.args}),
            );
        }
    }

    /// Asks again for what was refused, once its pause is over.
    pub(crate) fn log_again(&mut self) {
        if self.log.again.is_some_and(|due| due <= Instant::now()) {
            self.log.again = None;
            self.log.book.again();
            self.log_ask();
        }
    }

    pub(super) fn log_link(&mut self, online: bool) -> bool {
        let log = &mut self.log;
        if online {
            log.book.connected();
        }
        log.older = false;
        log.list = None;
        for (_, (blob, _)) in log.files.drain() {
            self.previews_asked.remove(&blob);
        }
        log.shown
    }

    /// The list again as the owner sees it.
    pub(crate) fn log_list(&mut self) -> &List {
        let online = self.online();
        let log = &mut self.log;
        let list = log
            .list
            .get_or_insert_with(|| log.book.list(&log.query, online));
        log.selected = crate::select::within(log.selected, list.chats.len());
        list
    }

    /// The list may read otherwise; the selected chat stays the selected one.
    pub(crate) fn log_relist(&mut self) {
        let named = |list: &List, at: usize| {
            let chat = list.chats.get(at)?;
            Some((chat.worker.clone(), chat.id.clone()))
        };
        let selected = (self.log.list.take()).and_then(|list| named(&list, self.log.selected));
        // At the top the owner looks at what is newest.
        let Some((worker, id)) = selected.filter(|_| self.log.selected > 0) else {
            return;
        };
        let chats = &self.log_list().chats;
        let at = (chats.iter()).position(|chat| chat.id == id && chat.worker == worker);
        if let Some(at) = at {
            self.log.selected = at;
        }
    }

    /// The answer to a request of the log's; none for another's.
    pub(super) fn log_answered(
        &mut self,
        request: &str,
        answer: Result<&Value, &String>,
    ) -> Option<Changed> {
        if let Some((blob, bytes)) = self.log.files.remove(request) {
            self.logged_part(blob, bytes, answer.ok());
            return Some(Changed::default());
        }
        if !self.log.book.waits_for(request) {
            return None;
        }
        let title = self.log.title();
        let changed = match answer {
            Ok(value) => self.log.book.answered(request, &value.to_string()),
            Err(why) => self.log.book.failed(request, Some(why)),
        };
        if let Some(say) = changed.say.filter(|_| self.log.shown) {
            self.toast = Some((say.to_owned(), true));
        }
        if let Some(ms) = changed.again_ms {
            let due = Instant::now() + Duration::from_millis(ms.into());
            self.log.again = Some(self.log.again.map_or(due, |known| known.min(due)));
        }
        let open = (self.log.open.as_ref()).is_some_and(|open| changed.chats.contains(open));
        if open {
            self.log.older = false;
        }
        if changed.list {
            self.log_relist();
        }
        Some(Changed {
            log: changed.list,
            // It names its messages by its title.
            log_open: open || self.log.title() != title,
            ..Changed::default()
        })
    }

    // MARK: Pictures

    /// Reads the log's picture `blob` for its preview; false for any other blob.
    pub(super) fn fetch_logged(&mut self, blob: &str) -> bool {
        let logged = vendetta_kit::log_view::file_of(blob).is_some();
        if logged {
            self.ask_part(blob.to_owned(), Vec::new());
        }
        logged
    }

    fn ask_part(&mut self, blob: String, bytes: Vec<u8>) {
        let Some([worker, hash, _]) = vendetta_kit::log_view::file_of(&blob) else {
            return;
        };
        let args = json!({"worker": worker, "hash": hash, "offset": bytes.len()});
        let request = self.next_id("picture");
        self.outbox
            .push(json!({"type": "log", "request": request, "action": "file", "args": args}));
        self.log.files.insert(request, (blob, bytes));
    }

    fn logged_part(&mut self, blob: String, mut bytes: Vec<u8>, value: Option<&Value>) {
        let part = value.and_then(|value| STANDARD.decode(value["data"].as_str()?).ok());
        match part {
            Some(part) if part.is_empty() => self.arrived.push(Arrived::Preview { blob, bytes }),
            Some(part) if bytes.len() + part.len() <= PICTURE => {
                bytes.extend(part);
                self.ask_part(blob, bytes);
            }
            // Its line stays.
            _ => {}
        }
    }
}
