//! The open chat, when it is drawn from the message log (docs/app-protocol.md, "A live chat from
//! the log"): its rows are followed while it is open, and the kit draws them with what came live.
use super::{Changed, Model, Name};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use vendetta_kit::log::{Ask, Changed as LogChanged, Stand};

/// How the asking for its older rows goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Older {
    Asked,
    /// Only the owner asks again.
    Refused,
}

#[derive(Default)]
pub(crate) struct Live {
    /// The open chat's name in the log; none for one drawn from its messages.
    pub name: Option<Name>,
    pub older: Option<Older>,
    /// The request its older rows come with.
    page: Option<String>,
    /// When it draws otherwise, though nothing comes.
    pub due: Option<Instant>,
    /// The topic `live_text` last asked this connection for.
    pub live_text: Option<String>,
}

/// How the open chat stood before an answer.
pub(super) struct Before {
    name: Name,
    stand: Stand,
    is_page: bool,
}

impl Model {
    /// Follows the open chat in the log, and no longer the one before it.
    fn follow_live(&mut self) {
        let log = self.chat.log_of(self.open.as_deref());
        let name = log.map(|log| (log.worker.clone(), log.chat.clone()));
        if name == self.log.live.name {
            return;
        }
        let was = std::mem::take(&mut self.log.live).name;
        // All chats may show the same one.
        if let Some(was) = was.filter(|was| self.log.open.as_ref() != Some(was)) {
            self.log.book.close(&was.0, &was.1);
        }
        if let Some((worker, chat)) = &name {
            self.log.book.open(worker, chat);
        }
        self.log.live.name = name;
    }

    /// Draws the open chat anew from its rows and what came live; nothing for one that has no log.
    /// Cheap where neither changed.
    pub(crate) fn draw_live(&mut self) {
        self.follow_live();
        self.log.live.due = None;
        let Some(topic) = self.open.clone().filter(|_| self.log.live.name.is_some()) else {
            return;
        };
        let now = super::super::now_ms();
        let again = self.chat.draw_logged(&topic, &mut self.log.book, now);
        let after = again.map(|ms| Duration::from_millis(ms.max(0).unsigned_abs()));
        self.log.live.due = after.map(|after| Instant::now() + after);
        // A page of notices alone draws no message.
        if self.is_logged(&topic)
            && self.log.live.older.is_none()
            && self.chat.drawn(&topic).is_empty()
        {
            self.load_older(&topic);
        }
    }

    /// Whether the open chat is to be drawn anew though nothing came.
    pub(crate) fn live_due(&mut self) -> bool {
        let due = self.log.live.due.take_if(|due| *due <= Instant::now());
        due.is_some()
    }

    /// Whether `topic` shows its rows of the log, and not, still, its messages.
    pub(crate) fn is_logged(&self, topic: &str) -> bool {
        !self.chat.draws_messages(topic)
    }

    /// `topic`'s name in the log, while it is the open chat.
    fn live_name(&self, topic: &str) -> Option<&Name> {
        let name = self.log.live.name.as_ref();
        name.filter(|_| self.open.as_deref() == Some(topic))
    }

    /// Whether Vendetta has older messages of the chat than are here.
    pub(crate) fn has_older(&self, topic: &str) -> bool {
        match self.live_name(topic) {
            Some((worker, chat)) => self.log.book.stand(worker, chat).more,
            None => self.chat.has_older(Some(topic)),
        }
    }

    pub(crate) fn loading_older(&self, topic: &str) -> bool {
        match self.live_name(topic) {
            Some(_) => self.log.live.older == Some(Older::Asked),
            None => self.chat.loading_older(Some(topic)),
        }
    }

    /// Asks for rows older than the open chat has: true when they are on their way.
    pub(super) fn older_live(&mut self, topic: &str) -> bool {
        if !self.has_older(topic) {
            return false;
        }
        self.log.live.older = Some(Older::Asked);
        self.log_ask();
        true
    }

    /// Tries again what could not be read of the open chat.
    pub(crate) fn retry_live(&mut self) {
        let Some((worker, chat)) = self.log.live.name.clone() else {
            return;
        };
        self.log.book.open(&worker, &chat);
        if self.log.live.older == Some(Older::Refused) {
            self.log.live.older = Some(Older::Asked);
        }
        self.log_ask();
    }

    /// Before the book is asked what it wants: older rows it could not take yet are wanted still.
    pub(super) fn want_older(&mut self) {
        if let (Some((worker, chat)), Some(Older::Asked)) =
            (&self.log.live.name, self.log.live.older)
        {
            self.log.book.older(worker, chat);
        }
    }

    pub(super) fn live_asked(&mut self, ask: &Ask) {
        let args = &ask.args;
        let is_of_it = (self.log.live.name.as_ref()).is_some_and(|(worker, chat)| {
            args.worker.as_ref() == Some(worker) && args.chat.as_ref() == Some(chat)
        });
        if is_of_it && ask.action == "page" && args.before.is_some() {
            self.log.live.page = Some(ask.id.clone());
        }
    }

    pub(super) fn live_before(&mut self, request: &str) -> Option<Before> {
        let name = self.log.live.name.clone()?;
        Some(Before {
            stand: self.log.book.stand(&name.0, &name.1),
            is_page: (self.log.live.page.take_if(|page| page == request)).is_some(),
            name,
        })
    }

    /// Whether an answer changed what the open chat shows.
    pub(super) fn live_answered(
        &mut self,
        before: Option<Before>,
        changed: &LogChanged,
        is_refused: bool,
    ) -> bool {
        let Some(before) = before else {
            return false;
        };
        if before.is_page {
            self.log.live.older = (is_refused && self.online()).then_some(Older::Refused);
        }
        let stand = self.log.book.stand(&before.name.0, &before.name.1);
        before.is_page || changed.chats.contains(&before.name) || stand != before.stand
    }

    /// The link came or went: what was asked over it is not on its way.
    pub(super) fn live_link(&mut self, online: bool) -> Changed {
        (
            self.log.live.older,
            self.log.live.page,
            self.log.live.live_text,
        ) = (None, None, None);
        if !online {
            self.chat.unlinked();
        }
        Changed {
            open: self.log.live.name.is_some(),
            ..Changed::default()
        }
    }

    /// Asks for the open logged chat's reply as it is written while it is on screen, or stops asking.
    pub(crate) fn sync_live_text(&mut self, shown: bool) {
        let topic = (self.online() && shown && !self.log.shown)
            .then_some(self.open.as_deref())
            .flatten()
            .filter(|topic| self.chat.log_of(Some(topic)).is_some())
            .map(str::to_owned);
        if topic == self.log.live.live_text {
            return;
        }
        let Some(frame) = self.chat.live_text_frame(topic.as_deref()) else {
            return;
        };
        self.outbox.push(frame);
        self.log.live.live_text = topic;
    }

    /// Marks a chat read and gives the mark to send, if it advanced; `all`: also past what is
    /// drawn of one of the log. One whose rows are not read shows nothing: nothing of it is read.
    pub(super) fn read_mark(&mut self, topic: &str, all: bool) -> Option<Value> {
        let is_shown = |log: &vendetta_app_wire::ChatInLog| {
            self.log.book.stand(&log.worker, &log.chat).read || self.chat.draws_messages(topic)
        };
        if !all && !self.chat.log_of(Some(topic)).is_none_or(is_shown) {
            return None;
        }
        let rows = self.chat.mark_rows_read(Some(topic), all);
        let upto = self.chat.mark_all_read(Some(topic));
        if rows.is_none() && upto.is_none() {
            return None;
        }
        let mut mark = json!({"topic": topic});
        if let Some(upto) = upto {
            mark["upto"] = json!(upto.to_string());
        }
        if let Some((n, log_chat)) = rows {
            (mark["n"], mark["log_chat"]) = (json!(n), json!(log_chat));
        }
        Some(mark)
    }
}
