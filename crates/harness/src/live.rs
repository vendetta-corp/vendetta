//! The reply an agent writes now, for those who read along (`read_agent_live`): what a native
//! helper, or whatever else hears the harness's text come, keeps of it, in memory alone.
//!
//! A bridge answers the `live` operation, `{"op":"live","after"?,"wait_ms"}`, with [`Answer`]'s
//! fields beside its usual ones: at once when something is new past `after`, else as something
//! comes, or empty after `wait_ms`. It says `"live": true` when inspected; one that doesn't is not
//! asked. It hears text only while someone asks, and for [`LINGER`] after.
//!
//! A harness without a bridge that writes the text elsewhere answers the same from there
//! ([`crate::Harness::live`]).
//!
//! The model's thinking is left out. It would come as blocks with a `kind`, which none has now: a
//! reader passes over a kind it doesn't know.

use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, time::Duration};
pub use vendetta_protocol::rpc::conversation::{LiveBlock, MAX_LIVE_WAIT_MS};

/// How long after the last read someone still counts as reading along: the next one is on its way.
pub const LINGER: Duration = Duration::from_secs(5);
/// The text one answer holds at most; what is left comes with the next.
const ANSWER_TEXT: usize = 64 * 1024;
/// Text past this is not kept: the reply's row brings it.
const BLOCK_TEXT: usize = 1024 * 1024;
/// Blocks kept, so that a reader hears what became of those it saw.
const BLOCKS: usize = 16;

struct Block {
    number: u64,
    text: String,
    /// How much of `text` its writer told since it last began over, which repeats what is here.
    told: usize,
    source: Option<String>,
    gone: bool,
    /// The change that touched it last.
    changed: u64,
}

/// The newest blocks of the reply. Whoever hears the text calls [`Self::write`],
/// [`Self::stored`] and [`Self::take_back`], with its own number for each block, rising.
pub struct Live {
    /// Of this keeper alone: a cursor of another's starts over.
    keeper: String,
    /// Starts over since: what an earlier cursor held is not known any more.
    cleared: u64,
    changes: u64,
    /// The last change of a block no longer kept: one who hasn't read it can't be told of it.
    dropped: u64,
    blocks: VecDeque<Block>,
}

/// What is new past a cursor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub cursor: String,
    pub reset: bool,
    pub blocks: Vec<LiveBlock>,
}

impl Answer {
    pub fn news(&self) -> bool {
        self.reset || !self.blocks.is_empty()
    }
}

/// `keeper.cleared.changes.block.length`: the changes read, and how much of the last block.
struct Cursor {
    changes: u64,
    block: u64,
    length: usize,
}

impl Live {
    /// `keeper` is this process's own, as a nonce, without a dot.
    pub fn new(keeper: String) -> Self {
        Self {
            keeper,
            cleared: 0,
            changes: 0,
            dropped: 0,
            blocks: VecDeque::new(),
        }
    }

    fn change(&mut self, number: u64) -> Option<&mut Block> {
        let at = self.blocks.iter().position(|b| b.number == number)?;
        self.changes += 1;
        self.blocks[at].changed = self.changes;
        self.blocks.get_mut(at)
    }

    /// More of block `number`, or with `whole` all of it so far.
    pub fn write(&mut self, number: u64, text: &str, whole: bool) {
        self.put(number, whole.then_some(0), text);
    }

    /// What another keeper's [`LiveBlock`] says of block `number`: `text` from byte `at` on.
    pub fn write_at(&mut self, number: u64, at: usize, text: &str) {
        self.put(number, Some(at), text);
    }

    fn put(&mut self, number: u64, at: Option<usize>, text: &str) {
        if self.blocks.iter().all(|b| b.number != number) {
            // The rest of one whose beginning never came is no text to show.
            if at != Some(0) || self.blocks.back().is_some_and(|last| last.number > number) {
                return;
            }
            if self.blocks.len() == BLOCKS {
                let oldest = self.blocks.pop_front();
                self.dropped = self.dropped.max(oldest.map_or(0, |block| block.changed));
            }
            self.blocks.push_back(Block {
                number,
                text: String::new(),
                told: 0,
                source: None,
                gone: false,
                changed: 0,
            });
        }
        let Some(block) = self.blocks.iter_mut().find(|b| b.number == number) else {
            return;
        };
        let at = at.unwrap_or(block.told);
        if !block.text.is_char_boundary(at) {
            return;
        }
        block.told = at;
        // Told again, as after a send that failed, it takes nothing back meanwhile.
        if !block.text[block.told..].starts_with(text) {
            if block.told + text.len() > BLOCK_TEXT {
                return;
            }
            block.text.truncate(block.told);
            block.text.push_str(text);
            block.told = block.text.len();
            self.change(number);
        } else {
            block.told += text.len();
        }
    }

    /// Block `number` is whole, and the transcript's record `source`.
    pub fn stored(&mut self, number: u64, source: &str) {
        if let Some(block) = self.change(number) {
            block.source = Some(source.to_owned());
        }
    }

    /// Block `number` is no part of the reply, stored or not.
    pub fn take_back(&mut self, number: u64) {
        if let Some(block) = self.change(number) {
            block.gone = true;
            block.text.clear();
            block.told = 0;
        }
    }

    /// Nobody reads along any more, or another conversation begins: nothing is kept.
    pub fn clear(&mut self) {
        if !self.blocks.is_empty() {
            self.blocks.clear();
            self.cleared += 1;
        }
    }

    fn cursor(&self, after: &str) -> Option<Cursor> {
        let mut parts = after.split('.');
        let known =
            parts.next()? == self.keeper && parts.next()?.parse::<u64>().ok()? == self.cleared;
        let cursor = Cursor {
            changes: parts.next()?.parse().ok()?,
            block: parts.next()?.parse().ok()?,
            length: parts.next()?.parse().ok()?,
        };
        let kept = (self.dropped..=self.changes).contains(&cursor.changes);
        (known && parts.next().is_none() && kept).then_some(cursor)
    }

    /// What is new past `after`; without one, or with one of before, the block being written.
    pub fn read(&self, after: Option<&str>) -> Answer {
        let known = after.and_then(|after| self.cursor(after));
        let reset = after.is_some() && known.is_none();
        let new = known.is_none();
        let mut read = known.unwrap_or(Cursor {
            changes: self.changes,
            block: 0,
            length: 0,
        });
        let since = read.changes;
        let mut left = ANSWER_TEXT;
        let mut blocks = Vec::new();
        let mut whole = true;
        let mut cut = 1;
        for block in &self.blocks {
            let shown = if new {
                block.source.is_none() && !block.gone
            } else {
                block.changed > since
            };
            if !shown {
                continue;
            }
            if left == 0 {
                whole = false;
                break;
            }
            let from = match block.number.cmp(&read.block) {
                std::cmp::Ordering::Less => block.text.len(),
                std::cmp::Ordering::Equal => read.length.min(block.text.len()),
                std::cmp::Ordering::Greater => 0,
            };
            let from = block.text.floor_char_boundary(from);
            let to = (block.text).floor_char_boundary((from + left).min(block.text.len()));
            whole = to == block.text.len();
            left = if whole { left - (to - from) } else { 0 };
            cut = block.changed;
            blocks.push(LiveBlock {
                block: format!("{}.{}", self.keeper, block.number),
                at: from as u64,
                text: block.text[from..to].to_owned(),
                source: block.source.clone().filter(|_| whole),
                gone: block.gone,
            });
            if block.number >= read.block {
                (read.block, read.length) = (block.number, to);
            }
        }
        // Cut short, the next read finds the same changes again, past the text given.
        read.changes = match (whole, new) {
            (true, _) => self.changes,
            (false, true) => cut - 1,
            (false, false) => since,
        };
        let Cursor {
            changes,
            block,
            length,
        } = read;
        Answer {
            cursor: format!(
                "{}.{}.{changes}.{block}.{length}",
                self.keeper, self.cleared
            ),
            reset,
            blocks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader as a client is one: what it shows, by block.
    #[derive(Default)]
    struct Reader {
        cursor: Option<String>,
        shown: Vec<LiveBlock>,
    }

    impl Reader {
        fn reads(&mut self, live: &Live) -> bool {
            let answer = live.read(self.cursor.as_deref());
            let news = answer.news();
            if answer.reset {
                self.shown.retain(|block| block.source.is_some());
            }
            for new in answer.blocks {
                let at = self.shown.iter().position(|b| b.block == new.block);
                if at.is_none() && (new.at > 0 || new.gone) {
                    continue;
                }
                let at = at.unwrap_or_else(|| {
                    self.shown.push(LiveBlock {
                        block: new.block.clone(),
                        ..Default::default()
                    });
                    self.shown.len() - 1
                });
                let held = &mut self.shown[at];
                assert!(new.at as usize <= held.text.len(), "a gap before {new:?}");
                held.text.truncate(new.at as usize);
                held.text.push_str(&new.text);
                held.source = new.source.or(held.source.take());
                if new.gone {
                    self.shown.remove(at);
                }
            }
            self.cursor = Some(answer.cursor);
            news
        }
        fn texts(&self) -> Vec<(&str, Option<&str>)> {
            (self.shown.iter())
                .map(|b| (b.text.as_str(), b.source.as_deref()))
                .collect()
        }
    }

    fn live() -> Live {
        Live::new("k".into())
    }

    #[test]
    fn a_reader_gets_each_piece_once_and_then_the_row_it_became() {
        let (mut live, mut reader) = (live(), Reader::default());
        assert!(!reader.reads(&live), "nothing is written");
        live.write(1, "Héll", true);
        assert!(reader.reads(&live) && !reader.reads(&live));
        live.write(1, "ö", false);
        live.stored(1, "row-1");
        live.write(2, "Next", true);
        assert!(reader.reads(&live));
        assert_eq!(reader.texts(), [("Héllö", Some("row-1")), ("Next", None)]);
        // One who comes now finds the first in the transcript.
        let mut late = Reader::default();
        assert!(!late.reads(&live) || late.texts() == [("Next", None)]);
        assert_eq!(late.texts(), [("Next", None)]);
        // Told whole again, as after a send that failed, nothing is there twice.
        live.write(2, "Next one", true);
        assert!(reader.reads(&live) && late.reads(&live));
        assert_eq!(reader.texts()[1], ("Next one", None));
        assert_eq!(late.texts(), [("Next one", None)]);
    }

    #[test]
    fn text_taken_back_goes_stored_or_not() {
        let (mut live, mut reader) = (live(), Reader::default());
        live.write(1, "Cut off", true);
        reader.reads(&live);
        live.take_back(1);
        live.write(2, "Again", true);
        reader.reads(&live);
        assert_eq!(reader.texts(), [("Again", None)]);
        live.stored(2, "row");
        reader.reads(&live);
        live.take_back(2);
        reader.reads(&live);
        assert!(reader.texts().is_empty());
        // One never told, and the rest of one never begun, say nothing.
        live.take_back(7);
        live.write(7, "tail", false);
        assert!(!reader.reads(&live));
    }

    #[test]
    fn text_told_again_in_parts_takes_nothing_back_meanwhile() {
        let (mut live, mut reader) = (live(), Reader::default());
        live.write(1, "One two", true);
        reader.reads(&live);
        live.write(1, "One", true);
        assert!(!reader.reads(&live));
        live.write(1, " two three", false);
        assert!(reader.reads(&live));
        assert_eq!(reader.texts(), [("One two three", None)]);
    }

    #[test]
    fn one_who_missed_the_end_of_a_block_no_longer_kept_starts_over() {
        let (mut live, mut slow, mut quick) = (live(), Reader::default(), Reader::default());
        live.write(1, "First", true);
        slow.reads(&live);
        live.stored(1, "one");
        quick.reads(&live);
        for number in 2..=BLOCKS as u64 + 1 {
            live.write(number, "Next", true);
        }
        assert!(!live.read(quick.cursor.as_deref()).reset);
        assert!(live.read(slow.cursor.as_deref()).reset);
        slow.reads(&live);
        assert!(slow.texts().iter().all(|(text, _)| *text == "Next"));
    }

    #[test]
    fn a_cursor_of_before_starts_over() {
        let (mut live, mut reader) = (live(), Reader::default());
        live.write(1, "Old", true);
        live.stored(1, "row");
        live.write(2, "Open", true);
        reader.reads(&live);
        reader.reads(&live);
        live.clear();
        live.write(3, "New", true);
        assert!(reader.reads(&live));
        assert_eq!(reader.texts(), [("New", None)]);
        let mut next = Live::new("other".into());
        next.write(1, "Next", true);
        assert!(reader.reads(&next));
        assert_eq!(reader.texts(), [("Next", None)]);
        for bad in [
            "",
            "k",
            "k.0.9.1.1",
            "k.0.0.0.0.0",
            "x.0.0.0.0",
            "k.0.-1.0.0",
        ] {
            assert!(live.read(Some(bad)).reset, "{bad}");
        }
        live.clear();
        assert!(live.read(None).blocks.is_empty());
    }

    #[test]
    fn a_long_text_comes_in_parts_and_its_row_with_the_last() {
        let (mut live, mut reader) = (live(), Reader::default());
        let text = "é".repeat(ANSWER_TEXT);
        live.write(1, "First", true);
        reader.reads(&live);
        live.stored(1, "one");
        live.write(2, &text, true);
        live.stored(2, "two");
        reader.reads(&live);
        assert_eq!(reader.texts()[1].1, None, "it is not whole");
        while reader.reads(&live) {}
        assert_eq!(
            reader.texts(),
            [("First", Some("one")), (text.as_str(), Some("two"))]
        );
        let mut late = Reader::default();
        live.write(3, &text, true);
        late.reads(&live);
        live.take_back(2);
        while late.reads(&live) {}
        assert_eq!(late.texts(), [(text.as_str(), None)]);
        live.write(3, &"x".repeat(BLOCK_TEXT), false);
        assert_eq!(live.blocks.back().unwrap().text.len(), text.len());
    }
}
