//! A worker's live agents, told to the coordinator: the whole list once, then
//! only the entries that changed. [`Teller`] is the end that has the list,
//! [`Copy`] the end that keeps it, told line by line ([`Told`]): each has the number
//! after the last, and one a minute the sum of the whole list. A copy that
//! missed a line or sums to something else asks for the whole list again.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

/// The first link protocol that says these lines.
pub const PROTOCOL: u32 = 9;

/// Of one worker's list, the most a copy keeps: entries, and bytes of them.
const MOST: usize = 65_536;
pub const MOST_BYTES: usize = 16 * 1024 * 1024;
/// A line longer than this goes in parts, so that a slow link carries what else
/// is said between them.
const PART: usize = 64 * 1024;
/// Sums told before a list past what a copy keeps is asked for again: an hour.
const TOO_MUCH_FOR: u32 = 60;

/// How long the changes after one that was told are gathered into the next line.
pub fn gather() -> Duration {
    vendetta_protocol::timer("AGENTS_GATHER", Duration::from_millis(500))
}

/// How often a worker looks at its list though nothing said that it changed.
pub fn look() -> Duration {
    vendetta_protocol::timer("AGENTS_LOOK", Duration::from_secs(10))
}

/// How often a line carries the sum of the whole list.
pub fn sum_every() -> Duration {
    vendetta_protocol::timer("AGENTS_SUM", Duration::from_secs(60))
}

/// How long a list whose worker tells nothing of it, not even its sum, is still
/// taken as right: two sums may go missing.
pub fn quiet_after() -> Duration {
    vendetta_protocol::deadline("AGENTS_QUIET", Duration::from_secs(150))
}

/// An agent as `list_agents` lists it, without its `id`, a handle of the
/// connection that listed it.
pub type Entry = Map<String, Value>;

/// One line about a worker's list. Its entries go by numbers the worker
/// gives them on this link.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Told {
    /// One more than the line's before it, but for a whole list.
    pub seq: u64,
    /// `changed` is the whole list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<(u32, Entry)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<u32>,
    /// What the list sums to with this line in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<u64>,
    /// The next line goes on with it: neither is taken without the last.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
}

fn size(entry: &Entry) -> usize {
    serde_json::to_vec(entry).map_or(0, |text| text.len())
}

impl Told {
    /// It in parts of about [`PART`], numbered on from its own number.
    fn parts(self) -> Vec<Self> {
        let mut parts = vec![Self {
            seq: self.seq,
            whole: self.whole,
            ..Self::default()
        }];
        let mut filled = 0;
        for (number, entry) in self.changed {
            let size = size(&entry);
            if filled > 0 && filled + size > PART {
                let last = parts.last_mut().expect("there is one");
                last.more = true;
                let seq = last.seq + 1;
                parts.push(Self {
                    seq,
                    ..Self::default()
                });
                filled = 0;
            }
            filled += size;
            let last = parts.last_mut().expect("there is one");
            last.changed.push((number, entry));
        }
        let last = parts.last_mut().expect("there is one");
        (last.gone, last.sum) = (self.gone, self.sum);
        parts
    }
}

/// A list's sum: of every entry with its number, in their order.
pub fn sum<'a>(entries: impl IntoIterator<Item = (&'a u32, &'a Entry)>) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for (number, entry) in entries {
        let text = serde_json::to_vec(entry).unwrap_or_default();
        for byte in number.to_le_bytes().iter().chain(&text) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// What names an entry between two looks: its process and conversation, and
/// which of those alike it is.
type Name = (String, String, usize);

/// The end that has the list: what it told, so that it tells only what is new.
#[derive(Default)]
pub struct Teller {
    seq: u64,
    told: Option<BTreeMap<u32, Entry>>,
    numbers: HashMap<Name, u32>,
    last: u32,
}

impl Teller {
    /// The next line tells the whole list.
    pub fn again(&mut self) {
        self.told = None;
    }

    /// [`Self::line`] as it goes over a link: in parts when it is long.
    pub fn lines(&mut self, agents: &Value, summed: bool) -> Vec<Told> {
        let line = self.line(agents, summed);
        let parts = line.map_or_else(Vec::new, Told::parts);
        self.seq = parts.last().map_or(self.seq, |last| last.seq);
        parts
    }

    /// The line that tells `agents`, a `list_agents` answer's, with their sum
    /// when `summed`; none when nothing is new.
    pub fn line(&mut self, agents: &Value, summed: bool) -> Option<Told> {
        let mut alike: HashMap<(String, String), usize> = HashMap::new();
        let mut numbers = HashMap::new();
        let mut now = BTreeMap::new();
        for entry in agents.as_array().into_iter().flatten() {
            let Some(mut entry) = entry.as_object().cloned() else {
                continue;
            };
            entry.remove("id");
            let text = |field: &str| {
                let text = entry.get(field).and_then(Value::as_str);
                text.unwrap_or_default().to_owned()
            };
            let (process, conversation) = (text("process_key"), text("conversation_key"));
            let nth = alike
                .entry((process.clone(), conversation.clone()))
                .or_default();
            let name = (process, conversation, *nth);
            *nth += 1;
            let number = self.numbers.get(&name).copied().unwrap_or_else(|| {
                self.last += 1;
                self.last
            });
            numbers.insert(name, number);
            now.insert(number, entry);
        }
        self.numbers = numbers;
        let whole = self.told.is_none();
        let told = self.told.take().unwrap_or_default();
        let changed: Vec<_> = (now.iter())
            .filter(|(number, entry)| told.get(number) != Some(entry))
            .map(|(number, entry)| (*number, entry.clone()))
            .collect();
        let gone: Vec<_> = (told.keys())
            .filter(|number| !now.contains_key(number))
            .copied()
            .collect();
        let line = (whole || summed || !changed.is_empty() || !gone.is_empty()).then(|| {
            self.seq += 1;
            Told {
                seq: self.seq,
                whole,
                changed,
                gone,
                sum: summed.then(|| sum(&now)),
                more: false,
            }
        });
        self.told = Some(now);
        line
    }
}

/// What a line did to a copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Took {
    /// The list is another now.
    Changed,
    /// It is as it was.
    Same,
    /// Not taken: a whole list was asked for and has not come, or the line's
    /// last part has not.
    Waiting,
    /// The copy is not what the worker has, and why: the whole list is to be
    /// asked for.
    Again(&'static str),
    /// It lists more than a copy keeps.
    TooMuch,
}

/// The end that keeps the list, empty until the first line.
#[derive(Clone, Debug, Default)]
pub struct Copy {
    /// The last line's number; none until the whole list came.
    seq: Option<u64>,
    /// The whole list is asked for.
    asked: bool,
    entries: BTreeMap<u32, Entry>,
    /// Each entry's length, and theirs together.
    sizes: HashMap<u32, usize>,
    bytes: usize,
    /// The parts of a line whose last has not come.
    part: Option<Part>,
    /// Sums still to come before a list that was too much is asked for again.
    too_much: u32,
}

/// A line, or its parts so far.
#[derive(Clone, Debug, Default)]
struct Part {
    seq: u64,
    whole: bool,
    /// With each entry's length, and theirs together.
    changed: Vec<(u32, Entry, usize)>,
    bytes: usize,
}

impl Copy {
    /// Its entries, once the whole list came.
    pub fn entries(&self) -> Option<impl Iterator<Item = &Entry>> {
        self.seq.map(|_| self.entries.values())
    }

    /// The entry numbered so.
    pub fn entry(&self, number: u32) -> Option<&Entry> {
        self.entries.get(&number)
    }

    /// What it last had, told by a link that ended or by this one.
    pub fn last(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    /// Its worker linked anew: what it had stays [`Self::last`]'s until the
    /// whole list comes.
    pub fn linked_again(&mut self) {
        self.seq = None;
        self.asked = false;
        self.part = None;
        self.too_much = 0;
    }

    /// Whether it was found wrong, and the whole list has not come yet.
    pub fn wrong(&self) -> bool {
        self.asked
    }

    /// The bytes of what it keeps.
    pub fn bytes(&self) -> usize {
        self.bytes + self.part.as_ref().map_or(0, |part| part.bytes)
    }

    fn is_too_much(&mut self) -> Took {
        *self = Self {
            asked: true,
            too_much: TOO_MUCH_FOR,
            ..Self::default()
        };
        Took::TooMuch
    }

    /// Takes the next line. A copy found wrong keeps what it has until the
    /// whole list comes.
    pub fn take(&mut self, line: Told) -> Took {
        self.take_within(line, MOST_BYTES)
    }

    /// [`Self::take`], keeping at most `most` bytes.
    pub fn take_within(&mut self, line: Told, most: usize) -> Took {
        let mut part = self.part.take().filter(|_| !line.whole);
        if !line.whole {
            let last = part.as_ref().map(|part| part.seq).or(self.seq);
            let next = last.is_some_and(|seq| line.seq == seq.wrapping_add(1));
            if (self.asked && part.is_none()) || !next {
                // Asked again each minute, should the asking have been lost.
                if self.asked && line.sum.is_none() {
                    return Took::Waiting;
                }
                // One that was too much may be shorter after a while.
                self.too_much = self.too_much.saturating_sub(1);
                if self.too_much > 0 {
                    return Took::Waiting;
                }
                self.asked = true;
                return Took::Again("a line of it is missing");
            }
        }
        let line_part = part.get_or_insert_with(|| Part {
            whole: line.whole,
            ..Part::default()
        });
        line_part.seq = line.seq;
        for (number, entry) in line.changed {
            let size = size(&entry);
            line_part.bytes += size;
            line_part.changed.push((number, entry, size));
        }
        if line_part.changed.len() > MOST || line_part.bytes > most {
            return self.is_too_much();
        }
        if line.more {
            self.part = part;
            return Took::Waiting;
        }
        let part = part.expect("this line is in it");
        let first = self.seq.is_none();
        let before = part.whole.then(|| {
            self.sizes.clear();
            self.bytes = 0;
            std::mem::take(&mut self.entries)
        });
        // Told anew after a copy found wrong, whose last line went unsaid.
        let asked = std::mem::take(&mut self.asked);
        self.too_much = 0;
        self.seq = Some(part.seq);
        let mut changed = false;
        for (number, entry, size) in part.changed {
            self.bytes = self.bytes + size - self.sizes.insert(number, size).unwrap_or(0);
            let is_news = self.entries.get(&number) != Some(&entry);
            changed |= is_news;
            self.entries.insert(number, entry);
        }
        for number in line.gone {
            self.bytes -= self.sizes.remove(&number).unwrap_or(0);
            changed |= self.entries.remove(&number).is_some();
        }
        if self.entries.len() > MOST || self.bytes > most {
            return self.is_too_much();
        }
        if line.sum.is_some_and(|told| told != sum(&self.entries)) {
            self.asked = true;
            return Took::Again("it sums to something else");
        }
        match first || asked || before.map_or(changed, |before| before != self.entries) {
            true => Took::Changed,
            false => Took::Same,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn agent(process: &str, state: &str) -> Value {
        json!({"id": format!("h-{state}"), "process_key": process, "conversation_key": process,
            "state": state})
    }

    fn states(copy: &Copy) -> Vec<String> {
        let entries = copy.entries().unwrap();
        entries
            .map(|entry| entry["state"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn only_what_changed_is_told_and_the_copy_is_the_list() {
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        assert!(copy.entries().is_none(), "an unheard list reads as none");
        let first = teller.line(&json!([agent("a", "idle"), agent("b", "idle")]), false);
        let first = first.unwrap();
        assert!(first.whole && first.changed.len() == 2, "{first:?}");
        assert!(
            first
                .changed
                .iter()
                .all(|(_, entry)| !entry.contains_key("id"))
        );
        assert_eq!(copy.take(first.clone()), Took::Changed);
        // Another order, and other handles, are no news.
        let mut other = agent("b", "idle");
        other["id"] = json!("h2");
        assert_eq!(
            teller.line(&json!([other, agent("a", "idle")]), false),
            None
        );
        // One changes, one goes, one comes.
        let next = json!([agent("a", "running"), agent("c", "new")]);
        let line = teller.line(&next, true).unwrap();
        assert!(!line.whole && line.seq == 2, "{line:?}");
        assert_eq!((line.changed.len(), line.gone.len()), (2, 1), "{line:?}");
        assert_eq!(copy.take(line.clone()), Took::Changed);
        assert_eq!(states(&copy), ["running", "new"]);
        // The sum alone.
        let line = teller.line(&next, true).unwrap();
        assert!(line.changed.is_empty() && line.gone.is_empty(), "{line:?}");
        assert_eq!(copy.take(line.clone()), Took::Same);
        // As it reads off the link.
        let text = serde_json::to_string(&line).unwrap();
        assert_eq!(serde_json::from_str::<Told>(&text).unwrap(), line);
    }

    #[test]
    fn agents_with_one_key_or_none_are_each_listed() {
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        let list = json!([agent("a", "1"), agent("a", "2"), {"state": "3"}, {"state": "4"}, "odd"]);
        copy.take(teller.line(&list, true).unwrap());
        assert_eq!(states(&copy), ["1", "2", "3", "4"]);
    }

    #[test]
    fn a_missed_line_or_another_sum_asks_for_the_whole_list_once() {
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        let list = |state: &str| json!([agent("a", state), agent("b", "idle")]);
        copy.take(teller.line(&list("1"), false).unwrap());
        // The second is lost.
        teller.line(&list("2"), false).unwrap();
        let third = teller.line(&list("3"), false).unwrap();
        assert!(matches!(copy.take(third.clone()), Took::Again(_)));
        assert_eq!(
            states(&copy),
            ["1", "idle"],
            "kept until the whole list comes"
        );
        let fourth = teller.line(&list("4"), false).unwrap();
        assert_eq!(copy.take(fourth.clone()), Took::Waiting);
        // The asking was lost too: the minute's line asks again.
        let summed = teller.line(&list("4"), true).unwrap();
        assert!(matches!(copy.take(summed.clone()), Took::Again(_)));
        teller.again();
        let whole = teller.line(&list("4"), false).unwrap();
        assert!(whole.whole);
        assert_eq!(copy.take(whole.clone()), Took::Changed);
        assert_eq!(states(&copy), ["4", "idle"]);
        // A copy that went wrong without a gap.
        copy.entries.pop_first();
        let summed = teller.line(&list("4"), true).unwrap();
        assert!(matches!(copy.take(summed.clone()), Took::Again(_)));
        teller.again();
        assert_eq!(
            copy.take(teller.line(&list("4"), true).unwrap()),
            Took::Changed
        );
        assert_eq!(states(&copy), ["4", "idle"]);
    }

    /// `line` with one entry in each part.
    fn apart(line: Told) -> Vec<Told> {
        let (seq, whole) = (line.seq, line.whole);
        let last = line.changed.len().max(1) - 1;
        let mut changed = line.changed.into_iter();
        let parts = (0..=last).map(|at| Told {
            seq: seq + at as u64,
            whole: whole && at == 0,
            changed: changed.next().into_iter().collect(),
            gone: if at == last {
                line.gone.clone()
            } else {
                Vec::new()
            },
            sum: line.sum.filter(|_| at == last),
            more: at < last,
        });
        parts.collect()
    }

    #[test]
    fn a_long_list_goes_in_parts_and_the_copy_changes_with_the_last() {
        let (mut teller, mut copy) = (Teller::default(), Copy::default());
        let list = |state: &str| {
            let rows =
                (0..100).map(|n| agent(&format!("p{n}"), &format!("{state}{}", "x".repeat(3000))));
            json!(rows.collect::<Vec<_>>())
        };
        copy.take(teller.line(&json!([agent("old", "old")]), false).unwrap());
        teller.again();
        let mut lines = teller.lines(&list("new"), true);
        assert!(lines.len() > 3, "{}", lines.len());
        let long = |line: &Told| serde_json::to_vec(line).unwrap().len() > PART + 8 * 1024;
        assert!(!lines.iter().any(long));
        let last = lines.pop().unwrap();
        for line in lines {
            assert_eq!(copy.take(line), Took::Waiting);
            assert_eq!(states(&copy), ["old"]);
        }
        assert_eq!(copy.take(last), Took::Changed);
        assert_eq!(copy.entries().unwrap().count(), 100);
        // The next is numbered on.
        let next = teller.lines(&json!([]), true).remove(0);
        assert_eq!(copy.take(next), Took::Changed);

        // A part lost: asked for again, the copy as it was.
        let mut lines = teller.lines(&list("later"), false);
        lines.remove(1);
        let took: Vec<_> = lines.into_iter().map(|line| copy.take(line)).collect();
        assert!(matches!(took[1], Took::Again(_)), "{took:?}");
        assert!(copy.wrong() && copy.entries().unwrap().count() == 0);
    }

    /// Any order of changes, lines lost, told twice and swapped, askings lost,
    /// new links: once lines come again, two sums bring the copy right.
    #[test]
    fn whatever_was_lost_the_copy_is_the_list_two_sums_later() {
        const LOSSY: u64 = 60;
        for seed in 1..=300 {
            let mut state = seed * 0x9e37_79b9;
            let mut random = move |below: u64| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state % below
            };
            let (mut teller, mut copy) = (Teller::default(), Copy::default());
            let mut list: Vec<Value> = Vec::new();
            let mut held = None;
            for step in 0..LOSSY + 12 {
                let lossy = step < LOSSY;
                for _ in 0..random(3) {
                    let at = random(list.len().max(1) as u64) as usize;
                    let new = agent(&format!("p{}", random(4)), &format!("s{}", random(3)));
                    match random(4) {
                        0 | 1 => list.push(new),
                        _ if list.is_empty() => {}
                        2 => drop(list.remove(at)),
                        _ => list[at] = new,
                    }
                }
                if lossy && random(40) == 0 {
                    teller = Teller::default();
                    copy.linked_again();
                    held = None;
                }
                let told = teller.line(&json!(list), step % 6 == 5);
                let mut lines: Vec<Told> = told.into_iter().collect();
                // Now and then an entry a line.
                if random(2) == 0
                    && let Some(line) = lines.pop()
                {
                    lines = apart(line);
                    teller.seq = lines.last().unwrap().seq;
                }
                if lossy && !lines.is_empty() {
                    match random(12) {
                        0 => drop(lines.remove(random(lines.len() as u64) as usize)),
                        1 => lines.push(lines[0].clone()),
                        2 if held.is_none() => held = lines.pop(),
                        _ => {}
                    }
                }
                if !lines.is_empty() {
                    lines.extend(held.take());
                }
                for line in lines {
                    if matches!(copy.take(line), Took::Again(_)) && (!lossy || random(4) != 0) {
                        teller.again();
                    }
                }
            }
            // The whole list last asked for.
            if let Some(line) = teller.line(&json!(list), true) {
                copy.take(line);
            }
            let mut real: Vec<String> = list
                .iter()
                .map(|agent| format!("{}{}", agent["process_key"], agent["state"]))
                .collect();
            let mut copied: Vec<String> = copy
                .entries()
                .unwrap()
                .map(|entry| format!("{}{}", entry["process_key"], entry["state"]))
                .collect();
            real.sort();
            copied.sort();
            assert_eq!(copied, real, "seed {seed}");
        }
    }

    #[test]
    fn a_list_past_what_a_copy_keeps_is_not_kept() {
        let mut copy = Copy::default();
        let many: Vec<Value> = (0..=MOST).map(|n| json!({"pid": n})).collect();
        let mut teller = Teller::default();
        let line = teller.line(&json!(many), false).unwrap();
        assert_eq!(copy.take(line.clone()), Took::TooMuch);
        assert!(copy.entries().is_none());
        // Its sums do not have it told whole each time.
        let sums = teller.line(&json!(many), true).unwrap();
        assert!(!sums.whole && sums.changed.is_empty() && sums.sum.is_some());
        let mut told = || copy.take(sums.clone());
        for _ in 1..TOO_MUCH_FOR {
            assert_eq!(told(), Took::Waiting);
        }
        assert!(matches!(told(), Took::Again(_)));
        let big = json!([{"title": "x".repeat(MOST_BYTES)}]);
        let line = Teller::default().line(&big, false).unwrap();
        assert_eq!(copy.take(line.clone()), Took::TooMuch);
    }
}
