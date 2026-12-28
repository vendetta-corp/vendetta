//! All chats: the chats read from the message log (docs/app-protocol.md, "The message log")
//! through the kit's `LogBook`, which the open chat of one draws from too (`live.rs`). It asks only
//! while the owner sees them, and keeps them in memory alone.
use super::live::Live;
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

/// The most of a picture read for its preview, and of a file to open it.
const PICTURE: usize = 32 * 1024 * 1024;
const OPENED: usize = 256 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Log {
    pub book: LogBook,
    /// All chats in place of the list.
    pub shown: bool,
    /// The last frame drew those, or the open chat from here.
    pub seen: bool,
    pub live: Live,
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
    /// Files being read, by request.
    files: HashMap<String, Reading>,
}

/// A file of the log, read in parts.
struct Reading {
    blob: String,
    bytes: Vec<u8>,
    /// The name to open it under; none for a picture's preview.
    opens: Option<String>,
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
        let shows = self.log.shown || self.log.live.name.is_some();
        if !shows || !self.log.seen || !self.online() {
            return;
        }
        self.want_older();
        for ask in self.log.book.asks() {
            self.live_asked(&ask);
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
        for (_, file) in log.files.drain() {
            self.previews_asked.remove(&file.blob);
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
        if let Some(file) = self.log.files.remove(request) {
            self.logged_part(file, answer);
            return Some(Changed::default());
        }
        if !self.log.book.waits_for(request) {
            return None;
        }
        let title = self.log.title();
        let live = self.live_before(request);
        let changed = match answer {
            Ok(value) => self.log.book.answered(request, &value.to_string()),
            Err(why) => self.log.book.failed(request, Some(why)),
        };
        let live_changed = self.live_answered(live, &changed, answer.is_err());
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
            open: live_changed,
            log: changed.list,
            // It names its messages by its title.
            log_open: open || self.log.title() != title,
            ..Changed::default()
        })
    }

    // MARK: Files

    /// Reads the log's picture `blob` for its preview; false for any other blob.
    pub(super) fn fetch_logged(&mut self, blob: &str) -> bool {
        self.read_logged(blob, None)
    }

    /// Reads the log's file `blob`, to open it as `opens` or preview it; false for any other blob.
    pub(super) fn read_logged(&mut self, blob: &str, opens: Option<String>) -> bool {
        let named = vendetta_kit::log_view::file_of(blob);
        let is_logged = named.is_some();
        if opens.is_some()
            && named.is_some_and(|[worker, ..]| vendetta_app_wire::shared_by(worker).is_some())
        {
            let why = "Pictures others share are shown here, never kept, so this can't be opened";
            self.toast = Some((why.to_owned(), true));
            return true;
        }
        let mut files = self.log.files.values();
        let is_opening = opens.is_some() && files.any(|f| f.blob == blob && f.opens.is_some());
        if is_logged && !is_opening {
            self.ask_part(Reading {
                blob: blob.to_owned(),
                bytes: Vec::new(),
                opens,
            });
        }
        is_logged
    }

    fn ask_part(&mut self, file: Reading) {
        let Some([worker, chat, hash, _]) = vendetta_kit::log_view::file_of(&file.blob) else {
            return;
        };
        let args =
            json!({"worker": worker, "chat": chat, "hash": hash, "offset": file.bytes.len()});
        let request = self.next_id("picture");
        self.outbox
            .push(json!({"type": "log", "request": request, "action": "file", "args": args}));
        self.log.files.insert(request, file);
    }

    fn logged_part(&mut self, mut file: Reading, answer: Result<&Value, &String>) {
        let part = answer.map(|value| STANDARD.decode(value["data"].as_str().unwrap_or("")));
        let most = if file.opens.is_some() {
            OPENED
        } else {
            PICTURE
        };
        let why = match part {
            Ok(Ok(part)) if part.is_empty() && !file.bytes.is_empty() => {
                let Reading { blob, bytes, opens } = file;
                match opens {
                    Some(name) => {
                        // Its hash tells it from another of the same name.
                        let hash =
                            vendetta_kit::log_view::file_of(&blob).map(|[_, _, hash, _]| hash);
                        self.open_bytes(hash.unwrap_or_default(), &name, &bytes);
                    }
                    None => self.arrived.push(Arrived::Preview { blob, bytes }),
                }
                return;
            }
            Ok(Ok(part)) if !part.is_empty() && file.bytes.len() + part.len() <= most => {
                file.bytes.extend(part);
                return self.ask_part(file);
            }
            Ok(Ok(part)) if !part.is_empty() => "It is too large to open here",
            Ok(_) => "It can no longer be opened",
            Err(why) => why,
        };
        // A preview stays its line.
        if file.opens.is_some() {
            self.toast = Some((why.to_owned(), true));
        }
    }
}
