//! The messages given to the program, and what became of each, to know one that comes again.

use std::collections::VecDeque;
use vendetta_harness::native::Delivery;

/// The most ids of messages kept.
const MAX_GIVEN: usize = 512;

/// Ids and fates alone, oldest first.
#[derive(Default)]
pub struct Given(VecDeque<(String, Delivery)>);

impl Given {
    pub fn fate(&self, id: &str) -> Option<Delivery> {
        let known = self.0.iter().find(|(given, _)| given == id);
        known.map(|(_, fate)| *fate)
    }
    /// Whether it was given and nothing became of it yet.
    pub fn waits(&self, id: &str) -> bool {
        self.fate(id) == Some(Delivery::Waiting)
    }
    pub fn note(&mut self, id: String, fate: Delivery) {
        if self.0.len() >= MAX_GIVEN {
            self.0.pop_front();
        }
        self.0.push_back((id, fate));
    }
    pub fn became(&mut self, id: &str, now: Delivery) {
        if let Some((_, fate)) = self.0.iter_mut().find(|(given, _)| given == id) {
            *fate = now;
        }
    }
    /// All of them, oldest first, and what became of each.
    pub fn all(&self) -> impl DoubleEndedIterator<Item = (&str, Delivery)> {
        self.0.iter().map(|(id, fate)| (id.as_str(), *fate))
    }
    /// Those nothing became of yet.
    pub fn unread(&self) -> impl Iterator<Item = &str> {
        let unread = self.0.iter();
        let unread = unread.filter(|(_, fate)| *fate == Delivery::Waiting);
        unread.map(|(id, _)| id.as_str())
    }
}

/// What a `/model X` or an `/effort X` is to change, and to what.
pub fn choice(text: &str) -> Option<(&'static str, &str)> {
    ["model", "effort"].into_iter().find_map(|what| {
        let to = text.strip_prefix('/')?.strip_prefix(what)?;
        let to = to.strip_prefix(char::is_whitespace)?.trim();
        (!to.is_empty()).then_some((what, to))
    })
}
