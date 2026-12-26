//! Which transcript entry a live message stands for: the chat shows one of the two. The same
//! words said again are another message, so each live message stands for one entry only.
use crate::{Sender, TextFormat};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Clocks of two hosts may differ by this much.
const SKEW_MS: i64 = 2 * 60 * 1000;
/// The same for a prompt, whose entry comes after it.
pub const EARLY_MS: i64 = SKEW_MS;
/// The longest a prompt waits for its agent, or a turn runs, for its entry to be found.
const TURN_MS: i64 = 12 * 60 * 60 * 1000;

/// Whether an entry of `entry_ms` may be the one a live message from `from` at `live_ms` came of.
/// A prompt is recorded once it was sent, at most `early` before.
pub fn may_copy(from: Sender, format: TextFormat, live_ms: i64, entry_ms: i64, early: i64) -> bool {
    let after = entry_ms - live_ms;
    match (from, format) {
        // A prompt is recorded once its agent takes it.
        (Sender::Owner, _) => (-early..=TURN_MS).contains(&after),
        // A running turn's responses are recorded all along it.
        (Sender::Agent, TextFormat::Progress) => (-TURN_MS..=TURN_MS).contains(&after),
        // A reply shows once it is recorded, maybe long after.
        (Sender::Agent, _) => (-TURN_MS..=SKEW_MS).contains(&after),
    }
}

/// The entries a live message stands for, each under the content key they share: a running
/// turn stands for one per response.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copies(Vec<(String, String)>);

impl Copies {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether it stands for the entry shown as message `id`.
    pub fn has(&self, id: &str) -> bool {
        self.0.iter().any(|(_, entry)| entry == id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(_, entry)| entry.as_str())
    }

    /// Whether a message of the content keys `same` may stand for one more entry, of `entry`.
    pub fn free(&self, same: &[String], entry: &[String]) -> bool {
        entry.iter().any(|key| {
            let count = same.iter().filter(|own| *own == key).count();
            count > self.0.iter().filter(|(taken, _)| taken == key).count()
        })
    }

    /// It stands for entry `id`, of the content keys `entry`.
    pub fn add(&mut self, entry: &[String], id: &str) {
        self.0
            .extend(entry.iter().map(|key| (key.clone(), id.to_owned())));
    }
}

/// What pairing reads of a message.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    pub id: &'a str,
    pub from: Sender,
    pub format: TextFormat,
    pub ts: i64,
    pub same: &'a [String],
}

/// Which of `live` each of `entries` is shown by, if any, the nearest in time first; what each
/// live message stands for so far is in `copies`, and grows.
pub fn pair(
    entries: &[Shown],
    live: &[Shown],
    copies: &mut [Copies],
    early: i64,
) -> Vec<Option<usize>> {
    let mut by_key: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, message) in live.iter().enumerate() {
        for key in message.same {
            by_key.entry(key).or_default().push(at);
        }
    }
    let mut near = Vec::new();
    for (entry, shown) in entries.iter().enumerate() {
        let lives = shown.same.iter().filter_map(|key| by_key.get(key.as_str()));
        for at in lives.flatten().copied() {
            let message = &live[at];
            if message.from == shown.from
                && may_copy(message.from, message.format, message.ts, shown.ts, early)
            {
                near.push((message.ts.abs_diff(shown.ts), entry, at));
            }
        }
    }
    near.sort_unstable();
    let mut paired = vec![None; entries.len()];
    for (_, entry, at) in near {
        let shown = &entries[entry];
        if paired[entry].is_none() && copies[at].free(live[at].same, shown.same) {
            copies[at].add(shown.same, shown.id);
            paired[entry] = Some(at);
        }
    }
    paired
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_stands_for_one_entry_of_each_text() {
        let keys = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
        let (own, mut copies) = (keys(&["go", "go shared"]), Copies::default());
        assert!(copies.free(&own, &own));
        copies.add(&own, "1");
        assert!(copies.has("1") && !copies.free(&own, &own));
        // A turn that said the same twice stands for both.
        let (turn, mut copies) = (keys(&["look", "look"]), Copies::default());
        copies.add(&turn[..1], "1");
        assert!(copies.free(&turn, &turn[..1]));
        copies.add(&turn[..1], "2");
        assert!(!copies.free(&turn, &turn[..1]));
    }

    #[test]
    fn each_entry_pairs_with_the_nearest_live_message() {
        let done = ["done".to_owned()];
        let at = |id, ts| Shown {
            id,
            from: Sender::Agent,
            format: TextFormat::Markdown,
            ts,
            same: &done,
        };
        let entries = [at("1", 1_000), at("2", 900_000), at("3", 1_800_000)];
        let mut copies = [Copies::default(), Copies::default()];
        let live = [at("a", 900_100), at("b", 1_800_100)];
        let paired = pair(&entries, &live, &mut copies, 0);
        assert_eq!(paired, [None, Some(0), Some(1)]);
        assert!(copies[0].has("2") && copies[1].has("3"));
        assert_eq!(pair(&entries[..1], &live, &mut copies, 0), [None]);
    }

    #[test]
    fn a_prompt_is_never_of_an_entry_before_it() {
        let hour = 60 * 60 * 1000;
        let may = |from, after| may_copy(from, TextFormat::Plain, hour, hour + after, 0);
        assert!(may(Sender::Owner, 0) && may(Sender::Owner, hour));
        assert!(!may(Sender::Owner, -hour));
        assert!(may(Sender::Agent, -hour) && !may(Sender::Agent, hour));
    }

    /// A worker's clock behind the one that stamped the prompt puts its entry before it.
    #[test]
    fn a_prompt_pairs_with_its_entry_by_a_clock_that_is_behind() {
        let go = ["go".to_owned()];
        let at = |id, ts| Shown {
            id,
            from: Sender::Owner,
            format: TextFormat::Plain,
            ts,
            same: &go,
        };
        let paired = |behind: i64| {
            let entries = [at("entry", 900_000 - behind)];
            let mut copies = [Copies::default()];
            pair(&entries, &[at("prompt", 900_000)], &mut copies, EARLY_MS)
        };
        assert_eq!(paired(30_000), [Some(0)]);
        assert_eq!(paired(2 * 60 * 1000), [Some(0)]);
        assert_eq!(paired(2 * 60 * 1000 + 1), [None]);
    }
}
