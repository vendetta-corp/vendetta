//! What a device holds, as its hello listed it (`known`), against what a chat shows: it is sent
//! the transcript history it lacks, once. A text alone never says it holds a message, as the
//! same words may have been said again since: each message it listed stands for one of the
//! chat's, its transcript entry by ID, a live one by its text and time. An app from before those
//! listed texts alone: the two are laid over each other in order.
use super::histories::in_a_turn;
use super::*;
use vendetta_app_wire::copies::{Copies, EARLY_MS, Shown, pair};

/// The chat's oldest messages looked for among a device's, and how many of what follows each
/// place say which place is meant.
const STARTS: usize = 5;
const RUN: usize = 8;

/// The messages a device held as it connected, by conversation.
#[derive(Debug, Default)]
pub(crate) struct Known {
    conversations: HashMap<String, Listed>,
    /// When it said so: nothing recorded later is among the texts.
    at_ms: i64,
}

/// One conversation's.
#[derive(Debug, Default)]
struct Listed {
    /// Transcript entries (`#ID`), and those a live message shows: a reply (`#ID+`), or the
    /// owner's of that ID (`#ID+LIVE`).
    entries: HashSet<String>,
    shown: HashMap<String, String>,
    /// Live messages, a content key each, with their time and whether they are a running turn's
    /// (`KEY@MS`, `KEY@MS+`).
    live: Vec<([String; 1], i64, bool)>,
    /// Content keys alone, oldest first, as apps listed them before.
    texts: Vec<String>,
}

impl Known {
    /// From a hello's `known`, each `CONVERSATION/MESSAGE`, the newest first.
    pub(crate) fn new(listed: impl IntoIterator<Item = String>, at_ms: i64) -> Self {
        let mut conversations: HashMap<String, Listed> = HashMap::new();
        for line in listed {
            let Some((conversation, message)) = line.rsplit_once('/') else {
                continue;
            };
            let held = conversations.entry(conversation.to_owned()).or_default();
            if let Some(id) = message.strip_prefix('#') {
                match id.split_once('+') {
                    Some((id, live)) => drop(held.shown.insert(id.to_owned(), live.to_owned())),
                    None => drop(held.entries.insert(id.to_owned())),
                }
            } else if let Some((key, time)) = message.split_once('@') {
                let (time, turn) = match time.strip_suffix('+') {
                    Some(time) => (time, true),
                    None => (time, false),
                };
                if let Ok(time) = time.parse() {
                    held.live.push(([key.to_owned()], time, turn));
                }
            } else {
                held.texts.push(message.to_owned());
            }
        }
        for held in conversations.values_mut() {
            held.texts.reverse();
        }
        Self {
            conversations,
            at_ms,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.conversations.is_empty()
    }

    /// The texts it holds of a chat, not which of its messages.
    pub(crate) fn texts(&self, conversation: &str) -> Overlap<'_> {
        let Some(known) = self.conversations.get(conversation) else {
            return Overlap::default();
        };
        let live = known.live.iter().flat_map(|(key, ..)| key);
        Overlap {
            texts: known.texts.iter().chain(live).map(String::as_str).collect(),
            exact: known.texts.is_empty(),
            any: true,
            ..Overlap::default()
        }
    }

    /// What it holds of a chat's `messages`, oldest first, that begin where the transcript
    /// `goes_on` before them.
    pub(crate) fn overlap<'a>(
        &'a self,
        conversation: &str,
        messages: impl Iterator<Item = &'a wire::Message>,
        goes_on: bool,
    ) -> Overlap<'a> {
        let mut overlap = self.texts(conversation);
        let Some(known) = self.conversations.get(conversation) else {
            return overlap;
        };
        let messages: Vec<&wire::Message> = messages
            .filter(|message| message.history || !message.same.is_empty())
            .collect();
        if overlap.exact {
            pair_with(known, &messages, goes_on, &mut overlap);
        } else {
            self.lay_over(known, &messages, goes_on, &mut overlap);
        }
        overlap
    }

    fn lay_over<'a>(
        &self,
        known: &'a Listed,
        messages: &[&'a wire::Message],
        goes_on: bool,
        overlap: &mut Overlap<'a>,
    ) {
        let Some(start) = start(&known.texts, messages, goes_on) else {
            return;
        };
        overlap.joined = true;
        let mut left: HashMap<&str, usize> = HashMap::new();
        for key in &known.texts[start..] {
            *left.entry(key).or_default() += 1;
        }
        for message in messages {
            let same = || message.same.iter().map(String::as_str);
            let listed = same().any(|key| left.get(key).is_some_and(|count| *count > 0));
            if !listed || message.ts > self.at_ms {
                continue;
            }
            for key in same() {
                if let Some(count) = left.get_mut(key) {
                    *count = count.saturating_sub(1);
                }
            }
            if message.history {
                overlap.held.insert(message.id.as_str());
            }
        }
    }
}

/// As the app itself would tell which entries its live messages stand for.
fn pair_with<'a>(
    known: &'a Listed,
    messages: &[&'a wire::Message],
    goes_on: bool,
    overlap: &mut Overlap<'a>,
) {
    // The entry of one from before these is before them too.
    let first = messages.iter().find(|message| message.history);
    let from_ms = first
        .filter(|_| goes_on)
        .map_or(i64::MIN, |first| first.ts - EARLY_MS);
    let listed = |id: &str| known.entries.contains(id);
    // Not one shown by a message of the owner's that was found to stand for another since.
    let entry_of = |live: &str| {
        let live = messages.iter().find(|message| message.id == live);
        live.and_then(|message| message.copy_of.as_deref())
    };
    let shown = |id: &str| {
        let live = known.shown.get(id);
        live.is_some_and(|live| live.is_empty() || entry_of(live).is_none_or(|entry| entry == id))
    };
    let entries = messages.iter().filter(|message| message.history);
    let (held, others): (Vec<&wire::Message>, Vec<&wire::Message>) =
        entries.partition(|message| listed(&message.id) || shown(&message.id));
    overlap.held.extend(held.iter().map(|m| m.id.as_str()));
    // A live message here has its place taken by its own: one of another time says the same words
    // again, but for a running turn, which goes on.
    let own = |message: &wire::Message| {
        let mut live = known.live.iter();
        live.any(|(same, ts, turn)| (*turn || *ts == message.ts) && message.same.contains(&same[0]))
    };
    let here = messages
        .iter()
        .filter(|message| !message.history && own(message));
    let others: Vec<&wire::Message> = here.copied().chain(others).collect();
    for from in [Sender::Owner, Sender::Agent] {
        let others = others.iter().filter(|message| message.from == from);
        let shown: Vec<Shown> = others
            .map(|message| Shown {
                id: &message.id,
                from,
                format: message.format,
                ts: message.ts,
                same: &message.same,
            })
            .collect();
        let live: Vec<Shown> = known
            .live
            .iter()
            .filter(|(_, ts, _)| *ts >= from_ms)
            .map(|(same, ts, turn)| Shown {
                id: "",
                from,
                format: match turn {
                    true => TextFormat::Progress,
                    false => TextFormat::Plain,
                },
                ts: *ts,
                same,
            })
            .collect();
        let mut copies = vec![Copies::default(); live.len()];
        let paired = pair(&shown, &live, &mut copies, EARLY_MS);
        let paired = shown.iter().zip(paired);
        overlap.held.extend(
            paired
                .filter(|(_, live)| live.is_some())
                .map(|(message, _)| message.id),
        );
    }
    // A reply may be held without the prompt before it, and the owner's message without what was
    // said before it elsewhere: that one says so only after an entry held, with none lacking since,
    // or where none is lacking at all.
    let held = |message: &wire::Message| overlap.held.contains(&*message.id);
    let lacks = |message: &wire::Message| message.history && !held(message);
    // A live one may be listed by its entry.
    let by_entry = |message: &wire::Message| {
        let entry = message.copy_of.as_deref();
        entry.is_some_and(|entry| listed(entry) || known.shown.contains_key(entry))
    };
    let lacks_any =
        |message: &wire::Message| !held(message) && !by_entry(message) && in_a_turn(message);
    let all = !messages.iter().any(|message| lacks(message));
    let whole = |lacks: &dyn Fn(&wire::Message) -> bool| -> HashSet<&'a str> {
        let mut whole = all;
        let settled = messages.iter().filter(|message| {
            whole = listed(&message.id) || whole && !lacks(message);
            whole
                && (listed(&message.id)
                    || message.from == Sender::Owner && (held(message) || by_entry(message)))
        });
        settled.map(|message| message.id.as_str()).collect()
    };
    let (settled, met) = (whole(&lacks), whole(&lacks_any));
    let missing = messages.iter().filter(|message| lacks_any(message));
    overlap.missing = missing.map(|message| message.id.as_str()).collect();
    (overlap.settled, overlap.met) = (settled, met);
    overlap.joined = overlap.settles(messages.iter().copied());
}

/// Where among `known` the chat's `messages` begin: where most of the first of them follow in
/// order, from the oldest of them it holds, the last such place.
fn start(known: &[String], messages: &[&wire::Message], goes_on: bool) -> Option<usize> {
    let is = |key: &str, message: &wire::Message| message.same.iter().any(|same| same == key);
    let mut best: Option<(usize, std::cmp::Reverse<usize>, usize)> = None;
    for at in 0..known.len() {
        let first = messages.iter().take(STARTS);
        let Some(from) = first
            .enumerate()
            .find(|(_, message)| is(&known[at], message))
        else {
            continue;
        };
        let mut place = at;
        let mut run = 0;
        for message in messages[from.0..].iter().take(RUN) {
            let ahead = known[place..].iter().take(2 * RUN);
            if let Some(next) = ahead.enumerate().find(|(_, key)| is(key, message)) {
                place += next.0 + 1;
                run += 1;
            }
        }
        best = best.max(Some((run, std::cmp::Reverse(from.0), at)));
    }
    let (run, _, at) = best?;
    // One text alone says little where more was said before it, or where the device should
    // hold more of what follows.
    let after = known.len() - at;
    let lone = run < 2 && (messages.len() > 1 && goes_on || after > RUN);
    (!lone).then_some(at)
}

/// A chat's messages a device holds.
#[derive(Debug, Default)]
pub(crate) struct Overlap<'a> {
    held: HashSet<&'a str>,
    /// Of those, the ones nothing before is missing of.
    settled: HashSet<&'a str>,
    /// As those, with no live message missing before them either; and all it lacks.
    met: HashSet<&'a str>,
    missing: HashSet<&'a str>,
    texts: HashSet<&'a str>,
    any: bool,
    /// It says which messages it holds, not their texts alone.
    pub(crate) exact: bool,
    /// What it holds reaches into the chat's messages: nothing is missing before them.
    pub(crate) joined: bool,
}

impl Overlap<'_> {
    /// Whether it holds anything of the chat.
    pub(crate) fn any(&self) -> bool {
        self.any
    }

    pub(crate) fn holds(&self, message: &wire::Message) -> bool {
        self.has(&message.id)
    }

    /// Whether one of `messages` is held, and with it all before it: not where an entry before
    /// it is lacking, as one of its own the owner wrote before the chat's history was read.
    pub(crate) fn settles<'m>(
        &self,
        mut messages: impl Iterator<Item = &'m wire::Message>,
    ) -> bool {
        let first = messages.find(|message| {
            let settled = self.settled.contains(message.id.as_str());
            settled || message.history && !self.has(&message.id)
        });
        first.is_some_and(|message| self.settled.contains(message.id.as_str()))
    }

    /// Whether `page`, oldest first, begins in what it holds whole: it needs none before it.
    pub(crate) fn meets<'m>(&self, mut page: impl Iterator<Item = &'m wire::Message>) -> bool {
        let known = |id: &str| self.met.contains(id) || self.missing.contains(id);
        let first = page.find(|message| known(&message.id));
        first.is_some_and(|message| self.met.contains(&*message.id))
    }

    pub(crate) fn has(&self, id: &str) -> bool {
        self.held.contains(id)
    }

    /// Whether `message`, which it lacks, says what another it holds says: it is sent without
    /// content keys, or the app would take it for that one.
    pub(crate) fn again(&self, message: &wire::Message) -> bool {
        message.history
            && (self.joined || self.exact)
            && message.same.iter().any(|key| self.says(key))
    }

    pub(crate) fn says(&self, key: &str) -> bool {
        self.texts.contains(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: u64, text: &str) -> wire::Message {
        let mut message = wire::Message::new(
            id.to_string(),
            None,
            Sender::Owner,
            id as i64,
            Kind::Text,
            text.into(),
        );
        message.same = vec![text.to_owned()];
        message.history = true;
        message
    }

    /// The IDs a device that holds `known`, oldest first, is sent of `chat`, numbered from 1.
    fn lacks(known: &[&str], chat: &[&str], goes_on: bool) -> Vec<u64> {
        let messages: Vec<_> = (1..)
            .zip(chat)
            .map(|(id, text)| message(id, text))
            .collect();
        let listed = known.iter().rev().map(|key| format!("c/{key}"));
        let known = Known::new(listed, i64::MAX);
        let overlap = known.overlap("c", messages.iter(), goes_on);
        let lacking = messages.iter().filter(|message| !overlap.holds(message));
        lacking.map(|message| message.id.parse().unwrap()).collect()
    }

    #[test]
    fn a_device_lacks_what_was_said_again() {
        let chat = ["a", "go", "b", "go", "c", "go"];
        assert_eq!(lacks(&chat, &chat, false), [] as [u64; 0]);
        assert_eq!(lacks(&chat[..4], &chat, false), [5, 6]);
        assert_eq!(lacks(&chat[..3], &chat, true), [4, 5, 6]);
        let long: Vec<String> = (0..30).map(|at| format!("text {at}")).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        assert_eq!(lacks(&long[..28], &long, true), [29, 30]);
        // Of a chat's newest alone, an older one of the same words tells nothing.
        assert_eq!(lacks(&long, &long[29..], true), [] as [u64; 0]);
        assert_eq!(lacks(&long, &long[2..3], true), [1]);
        // Older ones it holds past the chat's stand for none of these.
        assert_eq!(
            lacks(&["go", "x", "go", "y", "a", "go", "b"], &chat, true),
            [4, 5, 6]
        );
        // A prompt that waited shows before the reply it came after.
        assert_eq!(lacks(&["a", "go", "go", "b"], &chat, false), [5, 6]);
    }

    #[test]
    fn a_device_far_behind_holds_none_of_what_reads_alike() {
        let chat = ["go", "p", "q", "r"];
        assert_eq!(lacks(&["a", "go"], &chat, true), [1, 2, 3, 4]);
        assert_eq!(lacks(&["a", "b"], &chat, true), [1, 2, 3, 4]);
    }

    #[test]
    fn a_device_that_lists_ids_and_times_holds_exactly_those() {
        let messages: Vec<_> = (1..=4)
            .map(|id| {
                let mut message = message(id, "go");
                message.ts = id as i64 * 60_000;
                message
            })
            .collect();
        let holds = |known: &[&str]| -> Vec<&str> {
            let listed = known.iter().map(|line| format!("c/{line}"));
            let known = Known::new(listed, i64::MAX);
            let overlap = known.overlap("c", messages.iter(), true);
            let held = messages.iter().filter(|message| overlap.holds(message));
            held.map(|message| message.id.as_str()).collect()
        };
        assert_eq!(holds(&["#1", "#3"]), ["1", "3"]);
        // One it wrote at a time stands for the entry made right after.
        assert_eq!(holds(&["go@179000"]), ["3"]);
        assert_eq!(holds(&["#1", "go@119000"]), ["1", "2"]);
        assert_eq!(holds(&["other@60000"]), [] as [&str; 0]);
    }

    /// One of its own the owner wrote says nothing of what is before it, unless the device holds all
    /// there is.
    #[test]
    fn a_device_that_lacks_an_earlier_entry_may_lack_more() {
        let messages: Vec<_> = (1..=4)
            .map(|id| {
                let mut message = message(id, &format!("text {id}"));
                message.ts = id as i64 * 60_000;
                message
            })
            .collect();
        let joined = |known: &[&str]| {
            let listed = known.iter().map(|line| format!("c/{line}"));
            let known = Known::new(listed, i64::MAX);
            known.overlap("c", messages.iter(), true).joined
        };
        assert!(!joined(&["text 3@180000", "#4"]));
        assert!(!joined(&["text 1@60000"]) && joined(&["#1", "#4"]));
        let live = ["text 1@60000", "text 2@120000", "text 3@180000"];
        assert!(!joined(&live) && joined(&[&live[..], &["text 4@240000"]].concat()));
    }

    /// A page meets what the device holds only where it lacks no live message before that either.
    #[test]
    fn a_page_meets_what_a_device_holds_whole() {
        let messages: Vec<_> = (1..=4)
            .map(|id| {
                let mut message = message(id, &format!("text {id}"));
                (message.ts, message.history) = (id as i64 * 60_000, false);
                message
            })
            .collect();
        let meets = |known: &[&str]| {
            let listed = known.iter().map(|line| format!("c/{line}"));
            let known = Known::new(listed, i64::MAX);
            let overlap = known.overlap("c", messages.iter(), true);
            overlap.meets(messages.iter())
        };
        assert!(meets(&["text 1@60000"]) && meets(&["text 1@60000", "text 3@180000"]));
        assert!(!meets(&["text 2@120000", "text 3@180000"]) && !meets(&[]));
    }
}
