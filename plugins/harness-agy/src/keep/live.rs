//! The reply as agy writes it, a step at a time, for those who read along.

use super::Desk;
use serde_json::Value;
use std::time::{Duration, Instant};
use vendetta_harness::wire::row_source;

/// How long a step's row may take to come once its turn ended.
const ROW: Duration = Duration::from_secs(2);

/// The step a message id of agy's names.
pub(super) fn step(id: &Value) -> Option<u64> {
    id.as_str()?.strip_prefix("step-")?.parse().ok()
}

/// What agy says of a fault in the middle of a reply, a framed line of its own: no words of the
/// model's.
pub(super) fn notice(text: &str) -> Option<&str> {
    let said = text.strip_prefix('\n')?.strip_suffix('\n')?;
    let said = said.trim_start_matches('\n').strip_prefix("⚠ ")?;
    Some(said.trim()).filter(|said| !said.is_empty())
}

struct Step {
    step: u64,
    /// Its block's, for the readers.
    number: u64,
    /// Some of its words came; the lines agy sets before them are no part of its row.
    begun: bool,
}

#[derive(Default)]
pub(super) struct Live {
    next: u64,
    /// Steps shown whose rows are still to come, oldest first.
    open: Vec<Step>,
    /// The last step nothing more is shown of: it began while nobody read, or its row was read.
    passed: Option<u64>,
    /// The step under way may have begun before this keeper.
    joined: bool,
    ended: Option<Instant>,
}

impl Live {
    /// The turn goes on from the keeper before: what it was writing is not shown from its middle.
    pub(super) fn joined(&mut self) {
        self.joined = true;
    }

    /// More of `step`'s words.
    pub(super) fn wrote(&mut self, desk: &mut Desk, step: u64, text: &str) {
        let reading = desk.host.reads.reading();
        if std::mem::take(&mut self.joined) || !reading {
            self.passed = self.passed.max(Some(step));
        }
        if !reading {
            // One who comes later begins with the next step.
            self.open.clear();
            return;
        }
        if self.open.iter().all(|open| open.step != step) {
            if Some(step) <= self.passed {
                return;
            }
            self.ended = None;
            self.next += 1;
            self.open.push(Step {
                step,
                number: self.next,
                begun: false,
            });
        }
        let Some(open) = self.open.iter_mut().find(|open| open.step == step) else {
            return;
        };
        let text = match open.begun {
            true => text,
            false => text.trim_start_matches('\n'),
        };
        if !text.is_empty() {
            let first = !std::mem::replace(&mut open.begun, true);
            desk.host.reads.write(open.number, text, first);
        }
    }

    /// The transcript has `step` as the row `id`.
    pub(super) fn row(&mut self, desk: &mut Desk, step: u64, id: &str, row: &Value) {
        self.passed = self.passed.max(Some(step));
        let Some(at) = self.open.iter().position(|open| open.step == step) else {
            return;
        };
        let open = self.open.remove(at);
        if row["status"] != "DONE" {
            return desk.host.reads.take_back(open.number);
        }
        // Its words come after its thoughts there.
        let thinks = row["thinking"].as_str();
        let thoughts = usize::from(thinks.is_some_and(|text| !text.trim().is_empty()));
        desk.host
            .reads
            .stored(open.number, &row_source(id, thoughts));
    }

    /// The turn is over: the rows that are to come do so soon.
    pub(super) fn ended(&mut self) {
        self.joined = false;
        self.ended = Some(Instant::now() + ROW);
    }

    /// Takes back what no row came for.
    pub(super) fn tick(&mut self, desk: &mut Desk, now: Instant) {
        if self.ended.is_some_and(|until| now >= until) {
            self.ended = None;
            for open in self.open.drain(..) {
                desk.host.reads.take_back(open.number);
            }
        }
    }

    /// When the transcript is worth a look again: while someone waits for a row's name.
    pub(super) fn due(&self) -> Option<Instant> {
        let waits = self.ended.is_some() && !self.open.is_empty();
        waits.then(|| Instant::now() + Duration::from_millis(100))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_is_a_framed_line_alone() {
        assert_eq!(notice("\n⚠ Quota reached.\n"), Some("Quota reached."));
        assert_eq!(notice("\n\n⚠ Quota reached.\n"), Some("Quota reached."));
        for words in ["⚠ Mind this.", "\n⚠ Mind", "Text\n⚠ x\n", "\n⚠ \n", ""] {
            assert_eq!(notice(words), None, "{words:?}");
        }
    }
}
