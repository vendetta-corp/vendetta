//! A long run of whatever may happen, in any order: the owner's and the agents' messages, agents that
//! exit, clear, move there and back, are closed, deleted, removed and added again, links that lose,
//! double and delay, and a process that fails or ends between any two reads and writes. The host looks
//! only where it has a reason to: a look for nothing would make up for a call that is never made.
//!
//! `VENDETTA_GROUPS_RUNS=N` makes N runs, and `VENDETTA_GROUPS_SEED=N` the run of one seed alone. A
//! run that fails prints its seed and what it did.

use crate::{
    desk::Desk,
    workers::{Agent, Is},
};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};
use vendetta_groups::*;

const RUNS: u64 = 100;
const STEPS: usize = 80;
/// Each is one agent's after another's.
const NAMES: [&str; 6] = ["Ann", "Bob", "Bob Ray", "Cid", "Dee", "Eve"];

/// SplitMix64.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, most: usize) -> usize {
        (self.next() % most as u64) as usize
    }

    fn one_in(&mut self, many: usize) -> bool {
        self.below(many) == 0
    }
}

/// Prints how to run it again when it fails.
struct Seed {
    seed: u64,
    did: Vec<String>,
}

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", self.did.join("\n"));
            eprintln!("this was VENDETTA_GROUPS_SEED={}", self.seed);
        }
    }
}

struct World {
    desk: Desk,
    dice: Dice,
    seed: Seed,
    /// Calls that nobody waits for any more, and that may still arrive.
    late: Vec<(usize, Call)>,
    /// What came of calls, still on its way.
    answers: Vec<(Call, Answer)>,
    /// The agents that the host is to look at, or all: it has a reason for each.
    looks: Vec<Option<usize>>,
    /// Each agent's line in the list, as the host saw it last.
    listed: Vec<String>,
    said: usize,
    /// How many rows were looked at.
    looked: usize,
    /// Whom each text names, as its writer knew them.
    names: HashMap<String, Vec<No>>,
    /// The texts the owner's app was told are written.
    written: Vec<String>,
    /// How often the owner asked again, by text and member.
    again: HashMap<(String, No), usize>,
    /// How many prompts an agent was given were looked at.
    seen: Vec<usize>,
    /// How often a member was asked a text.
    asked: HashMap<(String, No), usize>,
    /// What each member's conversation was told beside, and how many it was told are left out.
    told: HashMap<(String, No), (HashSet<String>, usize)>,
}

/// The one word of a text that no other has.
fn word(text: &str) -> String {
    text.split_whitespace().next_back().unwrap().to_owned()
}

impl World {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed);
        let mut desk = Desk::of(&NAMES[..1 + dice.below(4)]);
        while desk.agents.len() < 5 {
            desk.agents.push(Agent::new(desk.agents.len()));
        }
        for agent in &mut desk.agents {
            agent.page = 1 + dice.below(3);
        }
        Self {
            seen: vec![0; desk.agents.len()],
            listed: desk.agents.iter().map(Agent::listing).collect(),
            looks: Vec::new(),
            desk,
            dice,
            seed: Seed {
                seed,
                did: Vec::new(),
            },
            late: Vec::new(),
            answers: Vec::new(),
            said: 0,
            looked: 0,
            names: HashMap::new(),
            written: Vec::new(),
            again: HashMap::new(),
            asked: HashMap::new(),
            told: HashMap::new(),
        }
    }

    fn did(&mut self, what: String) {
        self.seed.did.push(what);
    }

    /// A text that names some of `names`, and that no other is like.
    fn text(&mut self, names: &[(No, String)], most: usize) -> String {
        self.said += 1;
        let mut named = Vec::new();
        let mut text = String::new();
        for _ in 0..self.dice.below(most + 1) {
            let (no, name) = &names[self.dice.below(names.len())];
            named.push(*no);
            text.push_str(&format!("@{name}, "));
        }
        named.sort_unstable();
        named.dedup();
        // In some runs, now and then so long that few fit into a prompt.
        if self.seed.seed.is_multiple_of(8) && self.dice.one_in(12) {
            text.push_str(&"long ".repeat(4_000));
        }
        let word = format!("w{}w", self.said);
        text.push_str(&word);
        self.names.insert(word, named);
        text
    }

    fn some_member(&mut self) -> No {
        let most = self.desk.group().members.len() as u32;
        1 + self.dice.below(most.max(1) as usize) as u32
    }

    fn act(&mut self) {
        let at = self.dice.below(self.desk.agents.len());
        let no = self.some_member();
        if self.dice.one_in(6) {
            self.desk.disk.fails = Some((self.dice.below(12) as u32, self.dice.one_in(2)));
        }
        let act = self.dice.below(100);
        self.did(format!(
            "{act}: agent {at}, member {no}, fails {:?}",
            self.desk.disk.fails
        ));
        match act {
            0..12 if self.dice.one_in(3) => self.person_writes(),
            0..12 => self.owner_writes(),
            12..45 => self.carries(),
            45..60 => self.agent_answers(at),
            60..65 => self.exchange(at, no),
            65..69 => {
                let agent = &mut self.desk.agents[at];
                agent.reading = false;
                agent.is = [Is::Resting, Is::Busy, Is::Resting][self.dice.below(3)];
            }
            69..72 => self.desk.agents[at].exits(),
            72..75 => self.desk.agents[at].clears(),
            75..78 => self.moves(at),
            78 => self.desk.agents[at].is_closed(),
            79 if self.dice.one_in(3) => self.desk.agents[at].is_deleted(),
            80..83 => self.desk.agents[at].off ^= true,
            83 => self.may_have_arrived(at),
            84..87 => self.asks_again(),
            87 => self.cancels(),
            88 => {
                let no = self.dice.one_in(2).then_some(no);
                let _ = self.desk.keeper.stop(&mut self.desk.disk, OWNER, no);
            }
            79 => self.desk.agents[at].refuses ^= true,
            89..94 => {
                self.looks();
            }
            94..97 => self.restarts(),
            _ => self.arrives_late(),
        }
        for at in 0..self.desk.agents.len() {
            self.desk.agents[at].goes_on();
        }
        self.notices();
        self.holds();
    }

    /// One of the group's people, who joins as they first write and now and then leaves.
    fn person_writes(&mut self) {
        let there = self.desk.group().people().next().map(|person| person.no);
        let Some(from) = there else {
            let joining = JoiningPerson {
                is: PersonIs {
                    worker: String::new(),
                    name: "pia".into(),
                    created_ms: 1,
                },
                name: "Pia".into(),
                all: self.dice.one_in(2),
            };
            let _ = (self.desk.keeper).add_person(&mut self.desk.disk, joining);
            return;
        };
        if self.dice.one_in(12) {
            let _ = self.desk.keeper.remove(&mut self.desk.disk, from, None);
            return;
        }
        self.writes(from);
    }

    fn owner_writes(&mut self) {
        self.writes(OWNER);
    }

    fn writes(&mut self, from: No) {
        // Their app shows the names as the log has them: any step takes that in, also one for nobody.
        let (keeper, disk) = (&mut self.desk.keeper, &mut self.desk.disk);
        if keeper.rename(disk, 0, "") != Err(Refused::NotIn) {
            return;
        }
        let agents = self.desk.group().agents();
        let names: Vec<_> = agents.map(|one| (one.no, one.name.clone())).collect();
        let text = if names.is_empty() {
            self.text(&[], 0)
        } else {
            self.text(&names, 3)
        };
        let send = Send {
            from,
            ..self.desk.message(&text)
        };
        // Its app sends it until it hears that it is written.
        for _ in 0..4 {
            if self.desk.keeper.send(&mut self.desk.disk, &send).is_ok() {
                self.written.push(word(&text));
                return;
            }
            if self.dice.one_in(2) {
                self.restarts();
            }
        }
    }

    /// A call or an answer goes its way, in any order.
    fn carries(&mut self) {
        for _ in 0..1 + self.dice.below(6) {
            if !self.answers.is_empty() && self.dice.one_in(2) {
                let answer = self
                    .answers
                    .swap_remove(self.dice.below(self.answers.len()));
                let doubled = self.dice.one_in(8).then(|| answer.clone());
                self.hears(answer);
                if let Some(answer) = doubled {
                    self.hears(answer);
                }
            } else if let Some(call) = self.desk.disk.calls.pop_front() {
                match self.dice.below(10) {
                    0 => self.answers.push((call, Answer::Nothing)),
                    1 => {
                        self.answers.push((call.clone(), Answer::Nothing));
                        self.is_late(call);
                    }
                    2 => {
                        self.arrives(&call);
                        self.answers.push((call, Answer::Nothing));
                    }
                    _ => {
                        let answer = self.arrives(&call);
                        self.answers.push((call, answer));
                    }
                }
            }
        }
    }

    fn arrives(&mut self, call: &Call) -> Answer {
        self.desk.agents[Agent::of(&call.agent)].call(call)
    }

    fn arrives_late(&mut self) {
        if !self.late.is_empty() {
            let (here, call) = self.late.swap_remove(self.dice.below(self.late.len()));
            let agent = &mut self.desk.agents[Agent::of(&call.agent)];
            if agent.here == here {
                agent.call(&call);
            } else if call.what == What::Leave && agent.members[here] == Some(call.no) {
                agent.members[here] = None;
            }
        }
    }

    /// Nobody waits for a call any more, and it is still to arrive where it went.
    fn is_late(&mut self, call: Call) {
        let here = self.desk.agents[Agent::of(&call.agent)].here;
        self.late.push((here, call));
    }

    /// Something came of a call, or nothing: then the host looks again.
    fn hears(&mut self, (call, came): (Call, Answer)) {
        if matches!(came, Answer::Nothing) {
            self.looks.push(Some(Agent::of(&call.agent)));
        }
        let _ = (self.desk.keeper).answered(&mut self.desk.disk, call.id, came);
    }

    /// Its chat goes to the other computer, whose log may take a while to read it.
    fn moves(&mut self, at: usize) {
        self.desk.agents[at].moves();
        self.desk.agents[at].reading = self.dice.one_in(2);
        // No call is on its way for so long that the chat is back before it.
        self.late.retain(|(_, call)| {
            Agent::of(&call.agent) != at || !matches!(call.what, What::Turn { .. })
        });
    }

    /// The host sees whose line in the list changed, and what of its own failed.
    fn notices(&mut self) {
        for (at, agent) in self.desk.agents.iter().enumerate() {
            let listing = agent.listing();
            if self.listed[at] != listing {
                self.listed[at] = listing;
                self.looks.push(Some(at));
            }
        }
        if std::mem::take(&mut self.desk.disk.failed) {
            self.looks.push(None);
        }
    }

    /// Looks where the host has a reason to. False when it has none.
    fn looks(&mut self) -> bool {
        if self.looks.is_empty() {
            return false;
        }
        let at = self.looks.swap_remove(self.dice.below(self.looks.len()));
        let its = |member: &&Member| at.is_some_and(|at| Agent::of(&member.agent) == at);
        let members = self.desk.group().members.iter().filter(its);
        let mut nos: Vec<_> = members.map(|member| Some(member.no)).collect();
        if at.is_none() {
            nos.push(None);
        }
        for no in nos {
            let _ = self.desk.keeper.look(&mut self.desk.disk, no);
        }
        true
    }

    /// The names an agent's running or last turn knows.
    fn agent_answers(&mut self, at: usize) {
        let agent = &self.desk.agents[at];
        let Some(turn) = agent
            .turns
            .iter()
            .rev()
            .find(|turn| turn.state == TurnState::Running)
        else {
            // A late word of the last one.
            let last = agent
                .turns
                .iter()
                .rev()
                .find(|turn| turn.state == TurnState::Over);
            if let Some(turn) = last.filter(|turn| !turn.closed && !turn.own_chat).cloned()
                && self.dice.one_in(4)
            {
                let text = self.answer(&turn.id);
                let turn = self.desk.agents[at]
                    .turns
                    .iter_mut()
                    .find(|one| one.id == turn.id);
                let turn = turn.unwrap();
                let part = format!("part-{}", turn.replies.len());
                turn.replies.push(TurnReply {
                    part,
                    at_ms: 0,
                    text: Words(text),
                    cut: false,
                    files: 0,
                });
            }
            return;
        };
        let id = turn.id.clone();
        match self.dice.below(10) {
            0 => self.desk.agents[at].ends(Some(TurnEnd::Error)),
            1 => {
                self.desk.agents[at].running().unwrap().own_chat = true;
                self.desk.agents[at].ends(None);
            }
            more => {
                for _ in 0..1 + more / 5 {
                    let text = self.answer(&id);
                    self.desk.agents[at].says(self.desk.disk.ms, &text);
                }
                if !self.dice.one_in(3) {
                    self.desk.agents[at].ends(None);
                }
            }
        }
    }

    fn answer(&mut self, turn: &str) -> String {
        let names = self.desk.group().turn(turn).map(|turn| turn.names.clone());
        match names.filter(|names| !names.is_empty()) {
            Some(names) => self.text(&names, 2),
            None => self.text(&[], 0),
        }
    }

    /// Somebody is added, removed, or called as somebody else was.
    fn exchange(&mut self, at: usize, no: No) {
        let name = NAMES[self.dice.below(NAMES.len())];
        match self.dice.below(5) {
            0..3 => {
                let _ = self.desk.add(at, name);
            }
            3 => {
                let _ = self.desk.keeper.remove(&mut self.desk.disk, no, None);
            }
            _ => {
                let _ = self.desk.keeper.rename(&mut self.desk.disk, no, name);
            }
        }
    }

    /// Handed over as its worker ended: it knows no more, and its agent has it or not.
    fn may_have_arrived(&mut self, at: usize) {
        if let Some(got) = self.desk.agents[at].running() {
            got.state = TurnState::MayHaveArrived;
            got.closed = true;
        }
    }

    fn asks_again(&mut self) {
        let asks = &self.desk.group().asks;
        if asks.is_empty() {
            return;
        }
        let ask = &asks[self.dice.below(asks.len())];
        let (row, no) = (ask.row, ask.member);
        let before = self.asked_again(row, no);
        let _ = self
            .desk
            .keeper
            .ask_again(&mut self.desk.disk, OWNER, row, no);
        // Also one that was saved, though it said that it was not.
        *self.again.entry((before, no)).or_default() += 1;
    }

    fn asked_again(&self, row: i64, _: No) -> String {
        word(&self.desk.disk.rows[row as usize - 1].text.0)
    }

    fn cancels(&mut self) {
        let asks = &self.desk.group().asks;
        if !asks.is_empty() {
            let ask = &asks[self.dice.below(asks.len())];
            let (row, no) = (ask.row, ask.member);
            let by = [OWNER, ask.from][self.dice.below(2)];
            let _ = self.desk.keeper.cancel(&mut self.desk.disk, by, row, no);
        }
    }

    /// The process ends: what it called may still arrive, and what came of it is lost.
    fn restarts(&mut self) {
        self.did("restart".into());
        self.desk.disk.fails = None;
        self.answers.clear();
        while let Some(call) = self.desk.disk.calls.pop_front() {
            if self.dice.one_in(2) {
                self.is_late(call);
            }
        }
        self.desk.keeper = Keeper::open(&self.desk.disk.file).unwrap();
        let _ = self.desk.keeper.look(&mut self.desk.disk, None);
    }

    /// What has to be so at any time.
    fn holds(&mut self) {
        let group = self.desk.keeper.group();
        for member in &group.members {
            let turns = group.turns.iter().filter(|turn| turn.member == member.no);
            assert!(
                turns.filter(|turn| turn.is.is_open()).count() <= 1,
                "one turn at a time"
            );
        }
        let mut names: Vec<&str> = group.agents().map(|one| one.name.as_str()).collect();
        names.sort_unstable();
        assert!(
            names.is_sorted_by(|one, next| one < next),
            "each name once: {names:?}"
        );
        let file = String::from_utf8(self.desk.disk.file.clone()).unwrap();
        let words = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        assert!(!file.split('w').any(words), "words in the file");
        let rows = &self.desk.disk.rows[self.looked..];
        self.looked += rows.len();
        for row in rows.iter().filter(|row| row.data.what.is_none()) {
            let named = self.names[&word(&row.text.0)].iter().copied();
            let mut named: Vec<No> = named.filter(|no| Some(*no) != row.data.from).collect();
            let mut to = row.data.to.clone();
            to.sort_unstable();
            // Whoever left since the writer knew them is named in vain.
            named.retain(|no| to.contains(no) || group.is_agent(*no));
            // A reply is to a person who asked its member, too.
            let asked = |no: &No| {
                let mut before = self.desk.disk.rows.iter().filter(|one| one.n < row.n);
                row.data.turn.is_some()
                    && group.person(*no).is_some()
                    && before.any(|one| {
                        one.data.from == Some(*no)
                            && row
                                .data
                                .from
                                .is_some_and(|from| one.data.to.contains(&from))
                    })
            };
            assert!(
                to.iter().all(|no| named.contains(no) || asked(no)),
                "row {} asks a stranger",
                row.n
            );
        }
        self.prompts();
        self.six();
    }

    /// Looks at each prompt an agent was given since.
    fn prompts(&mut self) {
        for at in 0..self.desk.agents.len() {
            for got in self.desk.agents[at].given.split_off(0) {
                self.seen[at] += 1;
                let no = self.desk.group().turn(&got.id).map(|turn| turn.member);
                let turn = self.desk.group().turn(&got.id).cloned();
                let told = self.told.entry((got.chat.clone(), got.no)).or_default();
                let head = format!("\n[{} ", got.id);
                let mut parts = got.text.split(&head);
                let first = parts.next().unwrap();
                if let Some(left) = first.lines().find(|line| line.ends_with(" not here.")) {
                    told.1 += left.split(' ').next().unwrap().parse::<usize>().unwrap();
                }
                for part in parts.filter(|part| !part.starts_with("end]")) {
                    let (head, text) = part.split_once(":\n").unwrap();
                    // One that was cut lost its last word.
                    let text = text.trim_end();
                    let rows = self.desk.disk.rows.iter();
                    let word = word(text);
                    let row = rows.clone().find(|row| row.text.0.ends_with(&word));
                    let Some(row) = row.filter(|_| word.starts_with('w')) else {
                        assert!(head.contains(", cut here"), "{head}");
                        continue;
                    };
                    if !head.contains(", to you") {
                        assert!(told.0.insert(word.clone()), "{word} is told twice to {at}");
                        continue;
                    }
                    told.0.insert(word.clone());
                    // One that a failed step made is no turn of the group.
                    let no = no.expect("a turn of the group");
                    assert!(row.data.to.contains(&no), "{word} is not for {no}");
                    let times = self.asked.entry((word.clone(), no)).or_default();
                    *times += 1;
                    let most = 1 + self.again.get(&(word.clone(), no)).copied().unwrap_or(0);
                    assert!(*times <= most, "{word} is asked {times} times of {no}");
                }
                // Whatever was said is told, or it is told that it is left out.
                let Some(turn) = turn else { continue };
                let member = self.desk.group().member(turn.member).unwrap();
                let rows = self.desk.disk.rows.iter().filter(|row| {
                    row.n <= turn.upto
                        && row.data.what.is_none()
                        && row.data.from != Some(turn.member)
                        && self.desk.group().ask(row.n, turn.member).is_none()
                        && row.text.0.len() < 10_000
                });
                let lacks = rows
                    .filter(|row| !told.0.contains(&word(&row.text.0)))
                    .count();
                assert!(
                    lacks <= told.1,
                    "{lacks} lack to {}, told of {}",
                    member.name,
                    told.1
                );
            }
        }
    }

    /// Between two messages of the owner's agents ask at most six times by themselves.
    fn six(&self) {
        let rows = &self.desk.disk.rows;
        let mut since: HashMap<usize, usize> = HashMap::new();
        for ((word, no), times) in &self.asked {
            let row = rows.iter().find(|row| row.text.0.ends_with(word)).unwrap();
            let by_itself = !self.again.contains_key(&(word.clone(), *no));
            let is_agents = |from| self.desk.group().member(from).is_some();
            if row.data.from.is_some_and(is_agents) && by_itself {
                let before = &rows[..row.n as usize];
                let owners = before
                    .iter()
                    .filter(|row| row.data.from == Some(OWNER))
                    .count();
                *since.entry(owners).or_default() += times;
            }
        }
        assert!(since.values().all(|asks| *asks <= 6), "{since:?}");
        assert!(self.desk.group().agent_asks <= AGENT_ASKS);
        let mut people = self.desk.group().people();
        assert!(people.all(|person| person.asks <= PERSON_ASKS));
    }

    /// Everything works again, and all that is open comes to its end. Then a few things happen at
    /// once in that quiet, where no other look makes up for what goes wrong.
    fn ends(&mut self) {
        self.did("the end".into());
        self.desk.disk.fails = None;
        while !self.late.is_empty() {
            self.arrives_late();
        }
        self.rests();
        for _ in 0..4 {
            self.flurry();
            self.rests();
        }
        self.ended();
    }

    fn flurry(&mut self) {
        let at = self.dice.below(self.desk.agents.len());
        let happens = self.dice.below(8);
        self.did(format!("{happens} at agent {at} at once"));
        if self.dice.one_in(2) {
            self.desk.agents[at].is = Is::Busy;
            self.notices();
        }
        while self.looks() {}
        self.owner_writes();
        if self.dice.one_in(2) {
            self.delivers();
        }
        for step in 0..2 {
            match (happens, step) {
                (0..2, 0) => self.desk.agents[at].clears(),
                (2..5, 0) | (4, 1) => self.moves(at),
                (6.., 0) => self.is_another(at),
                (5, 0) => drop(self.desk.keeper.stop(&mut self.desk.disk, OWNER, None)),
                _ => {}
            }
            self.notices();
            while self.looks() {}
            if self.dice.one_in(2) {
                self.carries();
            }
        }
    }

    /// Taken out where its chat came to, and added again where it comes back to.
    fn is_another(&mut self, at: usize) {
        self.moves(at);
        self.notices();
        while self.looks() {}
        self.delivers();
        let key = self.desk.agents[at].key();
        let no = (self.desk.group().agents()).find_map(|one| (one.agent == key).then_some(one.no));
        if let Some(no) = no {
            let _ = self.desk.keeper.remove(&mut self.desk.disk, no, None);
            self.delivers();
        }
        self.moves(at);
        let _ = self.desk.add(at, NAMES[at]);
    }

    /// All calls and answers that are on their way arrive, and those that follow.
    fn delivers(&mut self) {
        let mut calls = 0;
        while !self.answers.is_empty() || !self.desk.disk.calls.is_empty() {
            while let Some(call) = self.desk.disk.calls.pop_front() {
                let answer = self.arrives(&call);
                self.answers.push((call, answer));
            }
            let answer = self.answers.remove(0);
            self.hears(answer);
            calls += 1;
            assert!(calls < 1_000, "the calls never end");
        }
    }

    /// Goes on until nothing is left to do, with no look but those that a host has a reason for.
    fn rests(&mut self) {
        for _ in 0..200 {
            for agent in &mut self.desk.agents {
                agent.off = false;
                agent.reading = false;
                agent.refuses = false;
                if agent.is == Is::Busy {
                    agent.is = Is::Resting;
                }
                agent.goes_on();
            }
            self.notices();
            while self.looks() {}
            self.delivers();
            self.notices();
            self.holds();
            for at in 0..self.desk.agents.len() {
                if self.desk.agents[at].running().is_some() {
                    let text = self.text(&[], 0);
                    self.desk.agents[at].says(0, &text);
                    self.desk.agents[at].ends(None);
                }
            }
            self.notices();
            if self.looks.is_empty() {
                return;
            }
        }
        panic!("it never comes to rest");
    }

    /// Nothing is lost, and nothing waits that nobody is to let go.
    fn ended(&self) {
        let (group, rows) = (self.desk.group(), &self.desk.disk.rows);
        for word in &self.written {
            let times = rows
                .iter()
                .filter(|row| row.text.0.ends_with(word.as_str()))
                .count();
            assert_eq!(times, 1, "{word} is in the log");
        }
        let open: Vec<_> = group
            .turns
            .iter()
            .filter(|turn| turn.is.is_open())
            .collect();
        let members: Vec<_> = self
            .desk
            .agents
            .iter()
            .map(|one| (one.key(), one.members))
            .collect();
        assert!(
            open.is_empty(),
            "{open:?} of {:?}, at work {members:?}",
            group.members
        );
        for row in rows.iter().filter(|row| row.data.what.is_none()) {
            for no in row.data.to.iter().filter(|no| group.is_agent(**no)) {
                let word = word(&row.text.0);
                let Some(ask) = group.ask(row.n, *no) else {
                    let turn = row.data.turn.as_deref().and_then(|turn| group.turn(turn));
                    assert!(
                        turn.is_some_and(|turn| turn.stopped),
                        "{word} never asked {no}"
                    );
                    continue;
                };
                assert_ne!(ask.state, AskState::Waiting, "{word} still waits for {no}");
                if ask.state != AskState::InTurn {
                    continue;
                }
                let turn = group.turn(ask.turn.as_ref().unwrap()).unwrap();
                let long = row.text.0.len() > 10_000;
                if matches!(turn.is, TurnIs::Over | TurnIs::MayHaveArrived) && !long {
                    assert!(
                        self.asked.contains_key(&(word.clone(), *no)),
                        "{word} got to {no}"
                    );
                }
                if turn.is == TurnIs::Cancelled {
                    let at = Agent::of(&group.member(*no).unwrap().agent);
                    let mut got = self.desk.agents[at].turns.iter();
                    assert!(got.any(|got| got.id == turn.id && got.state == TurnState::Cancelled));
                }
            }
        }
        for agent in self.desk.agents.iter().filter(|agent| !agent.deleted) {
            for got in &agent.turns {
                let turn = group.turn(&got.id);
                for reply in &got.replies {
                    let times = rows.iter().filter(|row| row.text == reply.text).count();
                    let stays = turn.is_some_and(|turn| group.is_agent(turn.member));
                    assert!(
                        times == 1 || times == 0 && !stays,
                        "{times} times {}",
                        got.id
                    );
                }
            }
        }
    }
}

fn run(seed: u64) -> usize {
    let mut world = World::new(seed);
    for _ in 0..STEPS {
        world.act();
    }
    world.ends();
    world.seen.iter().sum()
}

#[test]
fn nothing_is_lost_doubled_or_misled_whatever_happens() {
    let of = |name: &str| std::env::var(name).ok().map(|value| value.parse().unwrap());
    if let Some(seed) = of("VENDETTA_GROUPS_SEED") {
        run(seed);
        return;
    }
    let runs = of("VENDETTA_GROUPS_RUNS").unwrap_or(RUNS);
    // Whoever is free takes the next: some take much longer than others.
    let next = AtomicU64::new(0);
    let seeds = || Some(next.fetch_add(1, Ordering::Relaxed)).filter(|seed| *seed < runs);
    let share = || std::iter::from_fn(seeds).map(run).sum::<usize>();
    let given: usize = std::thread::scope(|threads| {
        let shares = [(); 4].map(|()| threads.spawn(share));
        shares.map(|share| share.join().unwrap()).iter().sum()
    });
    println!("{runs} runs, {given} prompts given");
    assert!(given as u64 > runs * 3, "the runs do something: {given}");
}
