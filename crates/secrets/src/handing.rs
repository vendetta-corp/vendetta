//! An answer on its way to a caller that may be out of reach, such as a sandbox's
//! agent while its link is down. What it holds stays where it was until the caller
//! has it: a typed value on its card, for as long as the card keeps one; an item's
//! in its provider, read again for each try. Only then is it audited `ok`, and only
//! then are its once grants used up. An entry `sent` comes before the first try, so one with
//! no outcome after it is an answer this worker ended over. Between tries nothing here
//! holds a value.

use crate::asks::Asking;
use crate::reveal::Revealing;
use crate::{ErrorCode, Secrets};
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// The audit's word for an answer on its way, whose outcome follows.
pub(crate) const SENT: &str = "sent";

pub struct Handing<'a>(Kind<'a>);

enum Kind<'a> {
    /// Nothing that could be lost: handed as it is, as often as asked.
    Plain(Result<Value, String>),
    Ask(Box<Asking<'a>>),
    Reveal(Box<Revealing<'a>>),
}

impl<'a> Handing<'a> {
    pub fn plain(result: Result<Value>) -> Self {
        Self(Kind::Plain(result.map_err(|error| format!("{error:#}"))))
    }

    pub(crate) fn ask(asking: Asking<'a>) -> Self {
        Self(Kind::Ask(Box::new(asking)))
    }

    pub(crate) fn reveal(revealing: Revealing<'a>) -> Self {
        Self(Kind::Reveal(Box::new(revealing)))
    }

    /// The answer, to be handed over now and dropped: nobody else gets it until
    /// [`Self::back`], or this ends; again without it when a try may have arrived. A
    /// refusal is final: the caller is told that. Audited as sent before it is returned.
    pub fn answer(&mut self, stop: &AtomicBool) -> Result<Value> {
        let answer = match &mut self.0 {
            Kind::Plain(result) => return result.clone().map_err(|error| anyhow!(error)),
            Kind::Ask(asking) => asking.answer().inspect(|_| asking.sending()),
            Kind::Reveal(revealing) => revealing.answer(stop).inspect(|_| revealing.sending()),
        };
        if let Err(error) = &answer {
            self.0 = Kind::Plain(Err(format!("{error:#}")));
        }
        answer
    }

    /// The caller did not get it: it is back where it was.
    pub fn back(&mut self) {
        match &mut self.0 {
            Kind::Plain(_) => {}
            Kind::Ask(asking) => asking.back(),
            Kind::Reveal(revealing) => revealing.back(),
        }
    }

    /// The caller has it.
    pub fn taken(self) {
        self.used("ok");
    }

    /// The caller may have it, and can no longer be asked: used, as a value given
    /// once is never given twice, but not audited `ok`.
    pub fn unsure(self) {
        self.used(ErrorCode::Failed.as_str());
    }

    fn used(self, outcome: &str) {
        match self.0 {
            Kind::Plain(_) => {}
            Kind::Ask(mut asking) => asking.used(outcome),
            Kind::Reveal(mut revealing) => revealing.used(outcome),
        }
    }

    /// The caller went without it: its agent is told where it waits.
    pub fn missed(mut self) {
        self.back();
        match self.0 {
            Kind::Plain(_) => {}
            Kind::Ask(mut asking) => asking.missed(),
            Kind::Reveal(revealing) => revealing.missed(),
        }
    }
}

impl Secrets {
    /// Tells `request`'s agent of a decision no call of its took away.
    pub(crate) fn unheard(&self, request: &str) {
        if let Some(open) = self.requests.get(request)
            && matches!(open.decision, Some(crate::Decision::Allowed(_)))
        {
            self.notice(&open, true);
        }
    }
}
