//! The owner's answer to a list or a field of an agent whose harness tells
//! what has its terminal's keys (`terminal_holds`): each key goes only once the
//! screen shows what the one before did, so Enter picks nothing but the option
//! the cursor is seen on, and submits nothing but the owner's words.

use crate::terminals::terminal::{Input, KeyPress};
use anyhow::Result;
use std::cell::Cell;
use std::time::{Duration, Instant};
use vendetta_harness::native::{Blocker, DialogChoice, FieldText, Holds};

/// How long a key may take to show on the screen.
const STEP: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);
/// How many readings in a row that tell nothing are a screen without it, not
/// one being drawn.
pub(super) const BLANK: u32 = 4;

/// What came of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Given {
    /// It is no longer what the terminal shows.
    Taken,
    /// The screen never showed the option, or the field: nothing was answered.
    NotShown,
    /// The terminal shows the same field, the owner's words still in it.
    Refused,
    /// Entered, and still what the terminal shows.
    Stayed,
}

pub(crate) struct Answering<'a> {
    /// What has the terminal's keys, a field against the text given.
    pub(crate) read: &'a dyn Fn(&str) -> Result<Option<Holds>>,
    pub(crate) input: &'a dyn Input,
    /// Whether the agent's process ended, its screen with it.
    pub(crate) ended: &'a dyn Fn() -> bool,
    pub(crate) closes_within: Duration,
    /// The answer is given by then, or not at all.
    pub(crate) until: Instant,
}

/// The list or the field asked, whatever its cursor is on and it holds.
#[derive(PartialEq)]
struct Asked(Option<String>, Vec<String>);

impl Asked {
    fn of(blocker: &Blocker) -> Self {
        match blocker {
            Blocker::Choice {
                question, options, ..
            } => Self(
                question.clone(),
                options.iter().map(|option| option.label.clone()).collect(),
            ),
            Blocker::Field { question, .. } => Self(question.clone(), Vec::new()),
            Blocker::Panel { name: text }
            | Blocker::Unknown { text }
            | Blocker::Pager { text, .. } => Self(Some(text.clone()), Vec::new()),
        }
    }
}

/// Whether the owner's `choice` of `blocker`, shown now, is given by looking.
pub(crate) fn gives(blocker: &Blocker, choice: &DialogChoice) -> bool {
    match (blocker, choice) {
        (
            Blocker::Choice {
                options, cursor, ..
            },
            DialogChoice::Option(at),
        ) => cursor.is_some() && *at < options.len(),
        (Blocker::Choice { words: Some(_), .. } | Blocker::Field { .. }, DialogChoice::Text(_)) => {
            true
        }
        _ => false,
    }
}

impl Answering<'_> {
    pub(crate) fn give(&self, blocker: &Blocker, choice: &DialogChoice) -> Result<Given> {
        match (blocker, choice) {
            // Enter would open the field of the owner's own words there.
            (
                Blocker::Choice {
                    words: Some(words), ..
                },
                DialogChoice::Option(at),
            ) if at == words => {
                let digit = char::from(b'1' + *at as u8);
                self.enter(&Asked::of(blocker), None, &digit.to_string())
            }
            (Blocker::Choice { .. }, DialogChoice::Option(at)) => {
                // A field there would be submitted as it is.
                if !matches!(self.moved_to(blocker, *at)?, Some(Blocker::Choice { .. })) {
                    return Ok(Given::NotShown);
                }
                self.enter(&Asked::of(blocker), Some(*at), "enter")
            }
            (Blocker::Choice { words, .. }, DialogChoice::Text(text)) => {
                let Some(field) = self.opened(blocker, words.unwrap_or_default())? else {
                    return Ok(Given::NotShown);
                };
                self.write(&field, text)
            }
            (field, DialogChoice::Text(text)) => self.write(field, text),
            _ => Ok(Given::NotShown),
        }
    }

    /// What `wanted` finds in what is read before `deadline`.
    fn seen<T>(
        &self,
        deadline: Instant,
        text: &str,
        wanted: impl Fn(Option<&Holds>) -> Option<T>,
    ) -> Result<Option<T>> {
        loop {
            // One unread is looked at again.
            let read = (self.read)(text);
            if let Ok(holds) = &read
                && let Some(found) = wanted(holds.as_ref())
            {
                return Ok(Some(found));
            }
            if Instant::now() >= deadline {
                return read.map(|_| None);
            }
            std::thread::sleep(POLL);
        }
    }

    /// When a key typed now would have shown.
    fn step(&self) -> Instant {
        (Instant::now() + vendetta_protocol::deadline("DIALOG_STEP", STEP)).min(self.until)
    }

    /// When an answer given now would have closed what asked.
    fn closing(&self) -> Instant {
        Instant::now() + self.closes_within
    }

    /// Moves the cursor of the list `blocker` to its option `to`: the list as
    /// it then shows, or the field that option is.
    fn moved_to(&self, blocker: &Blocker, to: usize) -> Result<Option<Blocker>> {
        let asked = Asked::of(blocker);
        let mut shown = blocker.clone();
        let Blocker::Choice { options, .. } = blocker else {
            return Ok(None);
        };
        for _ in 0..=2 * options.len() {
            let at = match &shown {
                Blocker::Choice {
                    cursor: Some(at), ..
                } => *at,
                Blocker::Choice { .. } => return Ok(None),
                _ => return Ok(Some(shown)),
            };
            if at == to {
                return Ok(Some(shown));
            }
            let key = if at < to { "down" } else { "up" };
            self.input.key(KeyPress::plain(key))?;
            let next = self.seen(self.step(), "", |holds| match holds {
                Some(Holds::View(next @ Blocker::Choice { cursor, .. }))
                    if Asked::of(next) == asked =>
                {
                    (*cursor != Some(at)).then(|| next.clone())
                }
                Some(Holds::View(next)) if field_of(next, &asked) => Some(next.clone()),
                _ => None,
            })?;
            let Some(next) = next else {
                return Ok(None);
            };
            shown = next;
        }
        Ok(None)
    }

    /// The field the option `at` of the list `blocker` opens.
    fn opened(&self, blocker: &Blocker, at: usize) -> Result<Option<Blocker>> {
        let asked = Asked::of(blocker);
        let shown = self.moved_to(blocker, at)?;
        if !matches!(shown, Some(Blocker::Choice { .. })) {
            return Ok(shown);
        }
        self.input.key(KeyPress::plain("enter"))?;
        self.seen(self.step(), "", |holds| match holds {
            Some(Holds::View(next)) if field_of(next, &asked) => Some(next.clone()),
            _ => None,
        })
    }

    /// Puts `text` in the open `field` in place of what is there, and submits it.
    fn write(&self, field: &Blocker, text: &str) -> Result<Given> {
        let asked = Asked::of(field);
        // What someone had half typed there does not come back.
        let erased = Cell::new(false);
        let unanswered = || match erased.get() {
            true => Given::Stayed,
            false => Given::NotShown,
        };
        if !self.cleared(&asked, &erased)? {
            return Ok(unanswered());
        }
        self.input.paste(text)?;
        let error = self.seen(self.step(), text, |holds| {
            error_of(holds, &asked, FieldText::Same)
        })?;
        let Some(error) = error else {
            let gone = self.cleared(&asked, &Cell::default())?;
            return Ok(if gone { unanswered() } else { Given::Stayed });
        };
        self.input.key(KeyPress::plain("enter"))?;
        let gone = Self::gone(&asked);
        // Without the words it took, it asks the same again.
        let without = Cell::new(0);
        let again = |holds: Option<&Holds>| {
            let left = matches!(holds, Some(Holds::View(now @ Blocker::Field { text, .. }))
                if *text != FieldText::Same && Asked::of(now) == asked);
            without.set(if left { without.get() + 1 } else { 0 });
            without.get() >= BLANK
        };
        let came = self.seen(self.closing(), text, |holds| {
            match error_of(holds, &asked, FieldText::Same) {
                Some(now) if now == error => None,
                Some(_) => Some(Given::Refused),
                None => (gone(holds) || again(holds)).then_some(Given::Taken),
            }
        });
        Ok(match came {
            Ok(Some(given)) => given,
            Ok(None) => Given::Refused,
            Err(_) if (self.ended)() => Given::Taken,
            Err(_) => Given::Stayed,
        })
    }

    /// Whether the field `asked` is empty now, cleared of what was in it, and
    /// whether that `erased` any.
    fn cleared(&self, asked: &Asked, erased: &Cell<bool>) -> Result<bool> {
        for nth in 0.. {
            let empty = self.seen(self.step(), "", |holds| match holds {
                Some(Holds::View(now @ Blocker::Field { text, .. }))
                    if Asked::of(now) == *asked =>
                {
                    Some(*text == FieldText::Empty)
                }
                _ => None,
            })?;
            match empty {
                Some(true) => return Ok(true),
                None => return Ok(false),
                Some(false) => {}
            }
            if Instant::now() >= self.until {
                break;
            }
            // Before the cursor, a line at a time, then after it.
            let key = if nth % 4 == 3 { 'k' } else { 'u' };
            erased.set(true);
            self.input.key(KeyPress::ctrl(key))?;
            std::thread::sleep(POLL);
        }
        Ok(false)
    }

    /// Types `key`, which answers what is `asked`, and sees it gone: a list
    /// whose cursor left the option it was `at` is the same asked again.
    fn enter(&self, asked: &Asked, at: Option<usize>, key: &str) -> Result<Given> {
        self.input.key(KeyPress::plain(key))?;
        let gone = Self::gone(asked);
        let again = |holds: Option<&Holds>| match holds {
            Some(Holds::View(Blocker::Choice { cursor, .. })) => at.is_some() && *cursor != at,
            _ => false,
        };
        let came = self.seen(self.closing(), "", |holds| {
            (gone(holds) || again(holds)).then_some(())
        });
        Ok(match came {
            Ok(Some(())) => Given::Taken,
            Err(_) if (self.ended)() => Given::Taken,
            _ => Given::Stayed,
        })
    }

    /// Whether each next reading is of something else than what was `asked`.
    fn gone(asked: &Asked) -> impl Fn(Option<&Holds>) -> bool {
        let blank = Cell::new(0);
        move |holds| {
            blank.set(if holds.is_none() { blank.get() + 1 } else { 0 });
            match holds {
                Some(Holds::View(now)) => Asked::of(now) != *asked,
                Some(_) => true,
                None => blank.get() >= BLANK,
            }
        }
    }
}

/// Whether `shown` is the field an option of the list `asked` is, or opens.
fn field_of(shown: &Blocker, asked: &Asked) -> bool {
    let Blocker::Field { question, .. } = shown else {
        return false;
    };
    let question = question.as_deref().unwrap_or_default();
    question.starts_with(asked.0.as_deref().unwrap_or_default())
}

/// What the field `asked`, holding `text`, says is wrong with it.
fn error_of(holds: Option<&Holds>, asked: &Asked, holding: FieldText) -> Option<Option<String>> {
    match holds {
        Some(Holds::View(now @ Blocker::Field { text, error, .. }))
            if *text == holding && Asked::of(now) == *asked =>
        {
            Some(error.clone())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
