//! Any order of events ([`World`]): after each the rules hold, and once nothing
//! new comes in, everything ends.

use crate::world::*;
use proptest::prelude::*;
use vendetta_groups::*;
use vendetta_protocol::rpc::groups::{Place, Why};

/// Names that read like another's, or are hard to find in a text.
const NAMES: [&str; 12] = [
    "Ana",
    "Ben",
    "Nora",
    "Backend API",
    "Docs lead",
    "New one",
    "ANA",
    "Ana 2",
    "iOS\u{a0}app",
    "The owner",
    "\u{201c}Best\u{201d} app",
    "Fix @Docs lead",
];

#[derive(Clone, Debug)]
enum Act {
    Send {
        by: u8,
        to: u8,
        re: Option<u8>,
        file: bool,
    },
    /// A person sends as much as they may in a minute, or tries to.
    Flood {
        by: u8,
        to: u8,
    },
    /// The app sends a message again under its ID.
    Again(u8),
    Resend {
        by: u8,
        entry: u8,
    },
    Cancel {
        by: u8,
        entry: u8,
    },
    Release(u8),
    Stop {
        by: u8,
        one: Option<u8>,
    },
    Remove(u8),
    /// A person leaves.
    Leaves,
    Join(u8),
    Invite(u8),
    Rename {
        who: u8,
        name: u8,
    },
    /// An agent goes on in a sandbox.
    Moves(u8),
    Clock(i32),
    /// The keeper's worker starts again, with the texts or without.
    Restart(bool),
    /// The next save fails, and its event is given again or not.
    Fails(bool),
    /// The transcripts an entry stands in are removed.
    Loses(u8),
    Linked,

    /// A call arrives: once or twice, seen taken or not, cut off or not.
    Arrives {
        call: u8,
        twice: bool,
        how: How,
    },
    /// A call is given up, and may arrive all the same.
    GivenUp {
        call: u8,
        lost: bool,
    },
    /// An answer arrives, once or twice.
    Answer {
        answer: u8,
        twice: bool,
    },
    /// An answer is lost.
    NoAnswer(u8),
    /// All goes well for a while: every call arrives and is answered.
    Delivers,
    /// So it does, and each agent at work names some in its answer and rests.
    Talk(u8),

    Tell(u8),
    More(u8),
    Away(u8),
    /// It says something, in its turn or after it.
    Says {
        no: u8,
        names: u8,
    },
    /// It answers in its own chat.
    Private(u8),
    Rests(u8),
    /// It gets a prompt that is not the group's.
    Busy(u8),
    /// It reaches its limit, or that resets.
    Limit(u8),
    Clears(u8),
    Exits(u8),
    /// The owner stops it for good.
    Pauses(u8),
    /// It cannot be started once it has exited, or can again.
    Breaks(u8),
}

fn act() -> impl Strategy<Value = Act> {
    let n = any::<u8>;
    let how = prop_oneof![
        6 => Just(How::Well),
        1 => Just(How::Unseen),
        1 => Just(How::Unsent),
    ];
    prop_oneof![
        20 => (n(), n(), any::<Option<u8>>(), any::<bool>())
            .prop_map(|(by, to, re, file)| Act::Send { by, to, re, file }),
        3 => (n(), n()).prop_map(|(by, to)| Act::Flood { by, to }),
        6 => n().prop_map(Act::Again),
        6 => (n(), n()).prop_map(|(by, entry)| Act::Resend { by, entry }),
        4 => (n(), n()).prop_map(|(by, entry)| Act::Cancel { by, entry }),
        6 => n().prop_map(Act::Release),
        4 => (n(), any::<Option<u8>>()).prop_map(|(by, one)| Act::Stop { by, one }),
        1 => n().prop_map(Act::Remove),
        1 => Just(Act::Leaves),
        3 => n().prop_map(Act::Join),
        2 => n().prop_map(Act::Invite),
        5 => (n(), n()).prop_map(|(who, name)| Act::Rename { who, name }),
        1 => n().prop_map(Act::Moves),
        3 => (-90_000..90_000).prop_map(Act::Clock),
        5 => any::<bool>().prop_map(Act::Restart),
        6 => any::<bool>().prop_map(Act::Fails),
        3 => n().prop_map(Act::Loses),
        3 => Just(Act::Linked),
        40 => (n(), any::<bool>(), how).prop_map(|(call, twice, how)| Act::Arrives { call, twice, how }),
        6 => (n(), any::<bool>()).prop_map(|(call, lost)| Act::GivenUp { call, lost }),
        40 => (n(), any::<bool>()).prop_map(|(answer, twice)| Act::Answer { answer, twice }),
        6 => n().prop_map(Act::NoAnswer),
        15 => Just(Act::Delivers),
        20 => n().prop_map(Act::Talk),
        15 => n().prop_map(Act::Tell),
        12 => n().prop_map(Act::More),
        3 => n().prop_map(Act::Away),
        20 => (n(), n()).prop_map(|(no, names)| Act::Says { no, names }),
        3 => n().prop_map(Act::Private),
        15 => n().prop_map(Act::Rests),
        3 => n().prop_map(Act::Busy),
        3 => n().prop_map(Act::Limit),
        4 => n().prop_map(Act::Clears),
        4 => n().prop_map(Act::Exits),
        2 => n().prop_map(Act::Pauses),
        3 => n().prop_map(Act::Breaks),
    ]
}

/// One of `all`, whatever the number.
fn one<T: Clone>(all: &[T], at: u8) -> T {
    all[usize::from(at) % all.len()].clone()
}

fn name(at: u8) -> &'static str {
    one(&NAMES, at)
}

impl World {
    fn pick(&self, at: u8) -> No {
        self.agents[usize::from(at) % self.agents.len()].no
    }

    fn entry(&self, at: u8) -> Option<String> {
        let entries = &self.desk.keeper.group().entries;
        // The latest first, so that small numbers mean what just happened.
        let at = usize::from(at) % entries.len().max(1);
        entries.iter().rev().nth(at).map(|entry| entry.id.clone())
    }

    fn reader(&self, by: u8) -> No {
        match by % 8 {
            0..4 => ANA,
            4 => BEN,
            5 => self.desk.keeper.group().people.last().unwrap().no,
            _ => OWNER,
        }
    }

    fn act(&mut self, act: Act) {
        self.desk.ms += 1000;
        match act {
            Act::Send { by, to, re, file } => {
                let agents = self.agents.iter().map(|agent| agent.no);
                let all: Vec<No> = agents.chain([ANA]).collect();
                let to: Vec<No> = (0..8)
                    .filter(|bit| to >> bit & 1 == 1)
                    .filter_map(|bit| all.get(bit).copied())
                    .collect();
                let re = re.and_then(|re| self.entry(re));
                self.sends(self.reader(by), &to, re, file);
            }
            Act::Flood { by, to } => {
                for _ in 0..PERSON_MINUTE {
                    self.sends(one(&[ANA, BEN], by), &[self.pick(to)], None, false);
                }
            }
            Act::Again(at) => {
                let sent = self.sends.iter().rev();
                let sent = sent.cycle().nth(at.into()).cloned();
                if let Some((event, _, text)) = sent {
                    self.says_so(event, Some(&text));
                }
            }
            Act::Resend { by, entry } => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Resend {
                        by: self.reader(by),
                        entry,
                        member: None,
                    });
                }
            }
            Act::Cancel { by, entry } => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Cancel {
                        by: self.reader(by),
                        entry,
                        member: None,
                    });
                }
            }
            Act::Release(entry) => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Release { entry });
                }
            }
            Act::Stop { by, one } => {
                let member = one.map(|one| self.pick(one));
                self.stops(self.reader(by), member);
            }
            Act::Remove(no) => {
                let no = self.pick(no);
                self.go(Event::Remove { by: OWNER, no });
            }
            Act::Leaves => {
                self.go(Event::Remove { by: BEN, no: BEN });
            }
            Act::Join(at) => self.joins(name(at)),
            Act::Invite(at) => self.invites(name(at)),
            Act::Rename { who, name: at } => {
                let no = match who % 8 {
                    0..5 => self.pick(who),
                    _ => self.reader(who),
                };
                let name = name(at).into();
                self.go(Event::Rename { no, name });
            }
            Act::Moves(no) => {
                self.go(Event::Gone {
                    no: self.pick(no),
                    why: Why::Place,
                    to: Some(Place::Sandbox {
                        worker: None,
                        name: "shop".into(),
                        created_ms: 1,
                    }),
                });
            }
            Act::Clock(by) => self.desk.ms += i64::from(by),
            Act::Restart(handed_over) => self.restarts(handed_over),
            Act::Fails(again) => self.fails = Some(again),
            Act::Loses(entry) => {
                if let Some(entry) = self.entry(entry) {
                    self.loses(&entry);
                }
            }
            Act::Linked => {
                self.go(Event::Linked);
            }
            Act::Arrives { call, twice, how } => {
                if !self.calls.is_empty() {
                    let at = usize::from(call) % self.calls.len();
                    self.arrives_so(at, twice, how);
                }
            }
            Act::GivenUp { call, lost } => {
                if !self.calls.is_empty() {
                    let at = usize::from(call) % self.calls.len();
                    self.gives_up(at, lost);
                }
            }
            Act::Answer { answer, twice } => {
                if !self.answers.is_empty() {
                    let at = usize::from(answer) % self.answers.len();
                    let (_, event) = self.answers.remove(at);
                    self.hears(event, twice);
                }
            }
            Act::NoAnswer(at) => {
                if !self.answers.is_empty() {
                    let at = usize::from(at) % self.answers.len();
                    let (call, _) = self.answers.remove(at);
                    self.hears(Event::NoAnswer(call), false);
                }
            }
            Act::Delivers => self.delivers(),
            Act::Talk(names) => {
                self.delivers();
                for no in self.agents.iter().map(|agent| agent.no).collect::<Vec<_>>() {
                    self.says(no, names, false);
                    self.agent(no).ends(None);
                    self.go(Event::More { no });
                    self.tell(no);
                }
                self.delivers();
            }
            Act::Tell(no) => self.tell(self.pick(no)),
            Act::More(no) => {
                let no = self.pick(no);
                self.go(Event::More { no });
            }
            Act::Away(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                agent.away = !agent.away;
                self.tell(no);
            }
            Act::Says { no, names } => self.says(self.pick(no), names, true),
            Act::Private(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                if let Some(Runs::Turn(turn)) = agent.runs.clone() {
                    agent.write(Line::Elsewhere(turn));
                }
            }
            Act::Rests(no) => {
                let no = self.pick(no);
                self.agent(no).ends(None);
            }
            Act::Busy(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                if agent.runs.is_none() {
                    agent.down = None;
                    agent.runs = Some(Runs::Private);
                }
            }
            Act::Limit(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                agent.limited = !agent.limited;
            }
            Act::Clears(no) => {
                let no = self.pick(no);
                self.agent(no).clears();
            }
            Act::Exits(no) => {
                let no = self.pick(no);
                self.agent(no).goes_down(Why::Exited);
            }
            Act::Pauses(no) => {
                let no = self.pick(no);
                self.agent(no).goes_down(Why::Paused);
            }
            Act::Breaks(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                agent.broken = !agent.broken;
            }
        }
    }
}

/// A group's whole life, with this many people; `spent`, as if each had asked
/// nearly all they may.
fn lives(people: usize, spent: bool, acts: Vec<Act>) {
    let mut world = World::new(people);
    if spent {
        world.desk.changed(|group| {
            for person in &mut group.people {
                person.asks = PERSON_ASKS - 3;
            }
        });
    }
    for no in 1..=AGENTS {
        world.tell(no);
    }
    for act in acts {
        world.act(act);
    }
    world.settles();
}

fn people() -> impl Strategy<Value = usize> {
    prop_oneof![4 => Just(2), 1 => Just(MAX_PEOPLE - 1)]
}

fn many() -> impl Strategy<Value = Vec<Act>> {
    prop::collection::vec(act(), 1..150)
}

/// As many cases as `PROPTEST_CASES` says, or its default.
fn orders() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        max_shrink_iters: 20_000,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(orders())]

    /// Marked slow (`.config/nextest.toml`): the gate runs the few below.
    #[test]
    fn the_rules_hold_in_any_order(people in people(), spent in any::<bool>(), acts in many()) {
        lives(people, spent, acts);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..orders() })]

    #[test]
    fn the_rules_hold_in_a_few_orders(people in people(), spent in any::<bool>(), acts in many()) {
        lives(people, spent, acts);
    }
}
