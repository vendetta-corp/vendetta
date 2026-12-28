//! A prompt while it is put together, and the places in it where the words of recordings go that
//! are not transcribed yet: beside the text, so nothing anyone writes can be taken for one.

use std::fmt;
use vendetta_protocol::rpc::conversation::Recording;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Words {
    pub(crate) text: String,
    /// In the order of the text.
    pub(crate) places: Vec<Recording>,
}

impl From<&str> for Words {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            places: Vec::new(),
        }
    }
}

impl From<String> for Words {
    fn from(text: String) -> Self {
        Self {
            text,
            places: Vec::new(),
        }
    }
}

impl Words {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.places.is_empty()
    }

    /// Nothing but blanks, nor will there be.
    pub(crate) fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && self.places.is_empty()
    }

    pub(crate) fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// The words of the recording `id` go here.
    pub(crate) fn place(&mut self, id: String, quoted: bool) {
        self.places.push(Recording {
            id,
            at: self.text.len(),
            quoted,
        });
    }

    pub(crate) fn append(&mut self, after: Self) {
        let by = self.text.len();
        self.text.push_str(&after.text);
        self.places
            .extend(after.places.into_iter().map(|place| Recording {
                at: place.at + by,
                ..place
            }));
    }

    /// `self` after `before`.
    pub(crate) fn after(self, before: impl Into<Self>) -> Self {
        let mut all = before.into();
        all.append(self);
        all
    }
}

impl fmt::Write for Words {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_go_where_their_places_are_whatever_the_text_says() {
        let mut words = Words::from("said: ");
        words.place("one".into(), false);
        words.push_str(" {one} \u{fdd0} é ");
        words.place("two".into(), true);
        words.place("three".into(), false);
        let words = words.after("before é\n");
        let filled =
            |said: [&str; 3]| Recording::fill(&words.text, &words.places, &said.map(str::to_owned));
        assert_eq!(
            filled(["{two}", "a \"b\"", "c"]).unwrap(),
            "before é\nsaid: {two} {one} \u{fdd0} é \"a \\\"b\\\"\"c"
        );
        assert_eq!(Recording::fill(&words.text, &words.places, &[]), None);
        let mut inside = words.places.clone();
        inside[0].at = "before \u{e9}".len() - 1;
        let said = ["", "", ""].map(str::to_owned);
        assert_eq!(Recording::fill(&words.text, &inside, &said), None);
        inside[0].at = words.text.len() + 1;
        assert_eq!(Recording::fill(&words.text, &inside, &said), None);
    }
}
