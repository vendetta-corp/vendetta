//! Which worker runs a job that runs once for the whole fleet: one pure decision of the
//! placement rules, what each worker said, and the time (docs/coordinator.md, "Jobs that run
//! once"). `leases.rs` keeps the facts and acts on it.

use std::{collections::HashMap, time::Duration};
use vendetta_base::{
    placement::{Place, plugin_on},
    settings::placement::Rule,
};
use vendetta_plugins::{Runs, shipped_manifest};
use vendetta_protocol::rpc::coordinator::{Lacks, job_plugin};

/// The plugin that keeps the fleet's library, and so its job.
pub const LIBRARY: &str = "library";

/// Whether `job` is the fleet's library's: its grant stays with its holder while that is
/// away.
pub fn keeps_library(job: &str) -> bool {
    job_plugin(job)
        .and_then(shipped_manifest)
        .is_some_and(|shipped| shipped.library)
}

/// A worker as the decision sees it. Every time here is [`vendetta_protocol_rt::boot_now`]'s.
#[derive(Clone, Debug)]
pub struct Computer {
    pub id: String,
    /// What the rules match it by: its host.
    pub place: Place,
    /// Another worker made its host: it is granted nothing.
    pub made: bool,
    /// Its Vendetta is too old to ask for jobs.
    pub old: bool,
    /// The Master runs there.
    pub master: bool,
    pub enrolled_ms: i64,
    pub link: Linked,
}

#[derive(Clone, Copy, Debug)]
pub enum Linked {
    /// Linked since.
    Since(Duration),
    /// Not linked since.
    Gone(Duration),
}

/// What a worker last said of a job it would run.
#[derive(Clone, Debug)]
pub struct Asked {
    pub at: Duration,
    /// Since when it has asked without a break and could run it.
    pub since: Duration,
    /// Why it can't run it.
    pub lacks: Option<Lacks>,
}

/// Who has the job, and when the coordinator last heard so.
#[derive(Clone, Copy, Debug)]
pub struct Holds<'a> {
    pub id: &'a str,
    pub heard: Duration,
}

pub struct Question<'a> {
    pub job: &'a str,
    pub rules: &'a [Rule],
    pub fleet: &'a [Computer],
    pub asked: &'a HashMap<String, Asked>,
    pub holds: Option<Holds<'a>>,
    /// The computer the owner named for the library: no other's grant of it outlasts its TTL.
    pub named: Option<&'a str>,
    /// When this coordinator started.
    pub started: Duration,
    pub now: Duration,
    /// How long a grant lasts unless renewed.
    pub ttl: Duration,
    /// How long a worker the rules prefer is back before the job returns to it.
    pub steady: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// Who runs it: the worker that has it, or the one that asks and gets it now.
    pub holder: Option<String>,
    /// That one is to stop it and let it go.
    pub hand_over: bool,
    /// Who gets it next.
    pub next: Option<String>,
    /// Every other worker, with why it can't run it; none for one that could.
    pub others: Vec<(String, Option<String>)>,
}

impl Question<'_> {
    /// Where the rules put `computer`, or why it may never have the job as they stand.
    fn place(&self, computer: &Computer) -> Result<usize, String> {
        if computer.made {
            return Err("it is a host another computer made".into());
        }
        match job_plugin(self.job) {
            Some(plugin) => {
                let once =
                    shipped_manifest(plugin).is_none_or(|shipped| shipped.runs == Runs::Once);
                plugin_on(self.rules, plugin, once, &computer.place)
            }
            None => Ok(0),
        }
    }

    /// Why `computer` can't run it now.
    fn why_not(&self, computer: &Computer) -> Option<String> {
        if let Err(why) = self.place(computer) {
            return Some(why);
        }
        if let Linked::Gone(since) = computer.link
            && self.now.saturating_sub(since) >= self.ttl
        {
            return Some("it is off".into());
        }
        if computer.old {
            return Some("it needs the update".into());
        }
        match self.asked(computer) {
            Some(asked) => asked.lacks.as_ref().map(|lacks| lacks.says().to_owned()),
            None => Some("it is not turned on there".into()),
        }
    }

    /// What it said within a TTL.
    fn asked(&self, computer: &Computer) -> Option<&Asked> {
        self.asked
            .get(&computer.id)
            .filter(|asked| self.now.saturating_sub(asked.at) < self.ttl)
    }

    /// Whether it may ask any moment: it linked only now, and has not said anything yet.
    fn just_linked(&self, computer: &Computer) -> bool {
        matches!(computer.link, Linked::Since(since)
            if self.now.saturating_sub(since) < self.ttl / 3)
            && self.asked(computer).is_none()
            && !computer.old
            && self.place(computer).is_ok()
    }

    /// Whether it is linked and could run it now.
    fn ready(&self, computer: &Computer) -> bool {
        matches!(computer.link, Linked::Since(_)) && self.why_not(computer).is_none()
    }

    /// Whether it has been ready without a break for [`Question::steady`].
    fn is_steady(&self, computer: &Computer) -> bool {
        let long = |since: Duration| self.now.saturating_sub(since) >= self.steady;
        matches!(computer.link, Linked::Since(since) if long(since))
            && self
                .asked(computer)
                .is_some_and(|asked| asked.lacks.is_none() && long(asked.since))
    }

    /// The order workers get it in: the rules' preference, then the one that had it last, the
    /// Master's, and the order they joined.
    fn order<'a>(&self, computer: &'a Computer) -> (usize, bool, bool, i64, &'a str) {
        let had = self.holds.is_some_and(|holds| holds.id == computer.id);
        (
            self.place(computer).unwrap_or(usize::MAX),
            !had,
            !computer.master,
            computer.enrolled_ms,
            computer.id.as_str(),
        )
    }

    /// The decision, as worker `asks` asks for the job.
    pub fn decide(&self, asks: Option<&str>) -> Decision {
        let known = |id: &str| self.fleet.iter().find(|computer| computer.id == id);
        // Nobody else gets it until its holder, had it heard nothing since, has stopped it.
        let lasting = self.holds.filter(|holds| {
            self.now < holds.heard.max(self.started) + self.ttl
                || keeps_library(self.job)
                    && self.named.is_none_or(|named| named == holds.id)
                    && known(holds.id).is_some_and(|computer| {
                        matches!(computer.link, Linked::Gone(_)) && self.place(computer).is_ok()
                    })
        });
        let (holder, hand_over) = match lasting {
            Some(holds) => {
                let place = known(holds.id).map(|computer| self.place(computer));
                let leaves = match place {
                    Some(Ok(place)) => self.fleet.iter().any(|computer| {
                        computer.id != holds.id
                            && self.place(computer).is_ok_and(|other| other < place)
                            && self.ready(computer)
                            && self.is_steady(computer)
                    }),
                    Some(Err(_)) => true,
                    // It was removed: its grant runs out.
                    None => false,
                };
                (Some(holds.id.to_owned()), leaves)
            }
            None => (
                asks.and_then(known)
                    .filter(|asks| self.gets(asks))
                    .map(|asks| asks.id.clone()),
                false,
            ),
        };
        let others = || {
            self.fleet
                .iter()
                .filter(|computer| Some(&computer.id) != holder.as_ref())
        };
        Decision {
            next: others()
                .filter(|computer| self.ready(computer))
                .min_by(|a, b| self.order(a).cmp(&self.order(b)))
                .map(|computer| computer.id.clone()),
            others: others()
                .map(|computer| (computer.id.clone(), self.why_not(computer)))
                .collect(),
            holder,
            hand_over,
        }
    }

    /// Whether `asks` gets the job, which nobody has: no other that comes before it is ready or
    /// linked only now.
    fn gets(&self, asks: &Computer) -> bool {
        // A coordinator that just started may not know who ran it.
        self.now >= self.started + self.ttl
            && self.ready(asks)
            && !self.fleet.iter().any(|other| {
                other.id != asks.id
                    && self.order(other) < self.order(asks)
                    && (self.ready(other) || self.just_linked(other))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::settings::placement::{Harnesses, Kind, On, Ons, Os};

    const TTL: u64 = 60;
    const STEADY: u64 = 180;
    /// Long after the coordinator started.
    const NOW: u64 = 10_000;

    fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// A fleet of `a` (the Master's), `b`, and `c`, all linked and asking for long.
    struct Case {
        fleet: Vec<Computer>,
        asked: HashMap<String, Asked>,
        rules: Vec<Rule>,
        holds: Option<(&'static str, u64)>,
        named: Option<&'static str>,
        started: u64,
        job: &'static str,
    }

    impl Case {
        fn new() -> Self {
            let computer = |(index, id): (usize, &str)| Computer {
                id: id.into(),
                place: Place {
                    name: id.into(),
                    worker: id.into(),
                    os: Os::Linux,
                    tags: Vec::new(),
                    kind: Kind::Host,
                },
                made: false,
                old: false,
                master: id == "a",
                enrolled_ms: index as i64,
                link: Linked::Since(secs(0)),
            };
            let mut case = Self {
                fleet: ["a", "b", "c"]
                    .into_iter()
                    .enumerate()
                    .map(computer)
                    .collect(),
                asked: HashMap::new(),
                rules: Vec::new(),
                holds: None,
                named: None,
                started: 0,
                job: "forges",
            };
            for id in ["a", "b", "c"] {
                case.asks(id, 5, 0, None);
            }
            case
        }

        /// `id` last asked `ago`, and has since `since`.
        fn asks(&mut self, id: &str, ago: u64, since: u64, lacks: Option<&str>) {
            self.asked.insert(
                id.into(),
                Asked {
                    at: secs(NOW - ago),
                    since: secs(since),
                    lacks: lacks.map(|says| Lacks::NotSetUp(says.to_owned())),
                },
            );
        }

        fn link(&mut self, id: &str, link: Linked) {
            let found = self.fleet.iter_mut().find(|one| one.id == id);
            found.unwrap().link = link;
        }

        /// A rule that puts the plugin on `names`, in that order.
        fn on(mut self, names: &[&str]) -> Self {
            let on = |name: &&str| On {
                worker: Some((*name).into()),
                ..On::default()
            };
            self.rules.push(Rule {
                plugins: Some(Harnesses::One("*".into())),
                on: Some(Ons::Many(names.iter().map(on).collect())),
                ..Rule::default()
            });
            self
        }

        /// Held by `id`, heard of `ago`.
        fn held(mut self, id: &'static str, ago: u64) -> Self {
            self.holds = Some((id, ago));
            self
        }

        fn decide(&self, asks: &str) -> Decision {
            Question {
                job: self.job,
                rules: &self.rules,
                fleet: &self.fleet,
                asked: &self.asked,
                holds: self.holds.map(|(id, ago)| Holds {
                    id,
                    heard: secs(NOW - ago),
                }),
                named: self.named,
                started: secs(self.started),
                now: secs(NOW),
                ttl: secs(TTL),
                steady: secs(STEADY),
            }
            .decide(Some(asks))
        }

        fn holder(&self, asks: &str) -> Option<String> {
            self.decide(asks).holder
        }

        fn why(&self, id: &str) -> Option<String> {
            let others = self.decide("nobody").others;
            others.into_iter().find(|(other, _)| other == id).unwrap().1
        }
    }

    #[test]
    fn the_library_stays_with_its_holder_while_that_is_away() {
        let away = |job: &'static str| {
            let mut case = Case::new().held("b", TTL * 10);
            case.job = job;
            case.link("b", Linked::Gone(secs(NOW - TTL * 10)));
            case
        };
        assert_eq!(away("forges").holder("a").as_deref(), Some("a"));
        assert_eq!(away(LIBRARY).holder("a").as_deref(), Some("b"));
        // The owner named another's library: this grant runs out like any other.
        let mut named = away(LIBRARY);
        named.named = Some("a");
        assert_eq!(named.holder("a").as_deref(), Some("a"));
        // The owner's rule moves it all the same.
        assert_eq!(away(LIBRARY).on(&["a"]).holder("a").as_deref(), Some("a"));
        // Linked and silent, it holds it no longer than any other job.
        let mut silent = Case::new().held("b", TTL * 10);
        silent.job = LIBRARY;
        silent.asks("b", TTL * 10, 0, None);
        assert_eq!(silent.holder("a").as_deref(), Some("a"));
    }

    #[test]
    fn a_free_job_goes_to_the_first_in_order_that_can_run_it() {
        // (the rule, who can't, who asks, who gets it)
        for (on, lacks, asks, gets) in [
            (&[][..], &[][..], "a", Some("a")),
            (&[], &[], "b", None),
            (&[], &["a"], "b", Some("b")),
            (&[], &["a"], "c", None),
            (&[], &["a", "b"], "c", Some("c")),
            (&["c", "a"], &[], "a", None),
            (&["c", "a"], &[], "c", Some("c")),
            (&["c", "a"], &["c"], "a", Some("a")),
            (&["c", "a"], &["c", "a"], "b", None),
        ] {
            let mut case = Case::new();
            if !on.is_empty() {
                case = case.on(on);
            }
            for id in lacks {
                case.asks(id, 5, 0, Some("its key can't be read"));
            }
            assert_eq!(
                case.holder(asks).as_deref(),
                gets,
                "{on:?} without {lacks:?}, {asks} asks"
            );
        }
    }

    #[test]
    fn one_that_linked_only_now_goes_before_those_after_it() {
        let mut case = Case::new();
        case.asked.remove("a");
        for (ago, gets) in [(TTL / 3 - 1, None), (TTL / 3, Some("b"))] {
            case.link("a", Linked::Since(secs(NOW - ago)));
            assert_eq!(case.holder("b").as_deref(), gets, "{ago}");
        }
        // Not one the rules keep it off, nor one that says it can't.
        case.link("a", Linked::Since(secs(NOW)));
        let ruled = Case {
            fleet: case.fleet.clone(),
            ..Case::new().on(&["b"])
        };
        assert_eq!(ruled.holder("b").as_deref(), Some("b"));
        case.asks("a", 0, NOW, Some("it did not start"));
        assert_eq!(case.holder("b").as_deref(), Some("b"));
        // One whose link ended is not waited for.
        case.asks("a", 5, 0, None);
        case.link("a", Linked::Gone(secs(NOW - 1)));
        assert_eq!(case.holder("b").as_deref(), Some("b"));
    }

    #[test]
    fn a_holder_keeps_it_a_whole_ttl_after_it_was_last_heard_of() {
        let mut case = Case::new();
        case.link("b", Linked::Gone(secs(NOW - TTL)));
        case.asked.remove("b");
        for (ago, holder) in [(TTL - 1, "b"), (TTL, "a")] {
            let case = Case {
                holds: Some(("b", ago)),
                fleet: case.fleet.clone(),
                asked: case.asked.clone(),
                ..Case::new()
            };
            assert_eq!(case.holder("a").as_deref(), Some(holder), "{ago}");
        }
        // A coordinator that just started counts from then, and grants nobody else anything.
        for (up, holder) in [(TTL - 1, Some("b")), (TTL, Some("a"))] {
            let mut case = Case::new().held("b", 5_000);
            case.started = NOW - up;
            case.link("b", Linked::Gone(secs(0)));
            assert_eq!(case.holder("a").as_deref(), holder, "{up}");
            case.holds = None;
            let free = holder.filter(|holder| *holder == "a");
            assert_eq!(case.holder("a").as_deref(), free, "{up}");
        }
        // Removed meanwhile, it may still run it: nobody else does before the TTL is over.
        let mut case = Case::new().held("gone", TTL - 1);
        assert_eq!(case.holder("a").as_deref(), Some("gone"));
        assert!(!case.decide("a").hand_over);
        case.holds = Some(("gone", TTL));
        assert_eq!(case.holder("a").as_deref(), Some("a"));
    }

    #[test]
    fn between_equals_it_stays_and_goes_back_only_to_one_the_rule_prefers_and_that_is_steady() {
        // With no rule the Master's computer takes nothing from another.
        let case = Case::new().held("b", 5);
        assert_eq!(case.decide("b").holder.as_deref(), Some("b"));
        assert!(!case.decide("b").hand_over);
        assert_eq!(case.decide("b").next.as_deref(), Some("a"));
        // One tag for both makes them equals too.
        let mut tagged = Case::new().held("b", 5);
        tagged.rules.push(Rule {
            plugins: Some(Harnesses::One("forges".into())),
            on: Some(
                On {
                    os: Some(Os::Linux),
                    ..On::default()
                }
                .into(),
            ),
            ..Rule::default()
        });
        assert!(!tagged.decide("b").hand_over);
        // (linked since, asking since, goes back)
        for (linked, asking, back) in [
            (STEADY, STEADY, true),
            (STEADY - 1, STEADY, false),
            (STEADY, STEADY - 1, false),
        ] {
            let mut case = Case::new().on(&["a", "b"]).held("b", 5);
            case.link("a", Linked::Since(secs(NOW - linked)));
            case.asks("a", 5, NOW - asking, None);
            assert_eq!(case.decide("b").hand_over, back, "{linked} {asking}");
            assert_eq!(case.decide("b").holder.as_deref(), Some("b"));
            assert_eq!(case.decide("b").next.as_deref(), Some("a"));
        }
        // Not to one that can't run it, nor one that stands later.
        let mut case = Case::new().on(&["a", "b", "c"]).held("b", 5);
        case.asks("a", 5, 0, Some("it did not start"));
        assert!(!case.decide("b").hand_over);
        assert_eq!(case.decide("b").next.as_deref(), Some("c"));
    }

    #[test]
    fn a_holder_the_rules_bar_hands_over_though_nobody_else_can() {
        let case = Case::new().on(&["elsewhere"]).held("b", 5);
        let decided = case.decide("b");
        assert!(decided.hand_over);
        assert_eq!(decided.next, None);
        // A host another computer made never has one.
        let mut case = Case::new();
        for computer in &mut case.fleet {
            computer.made = true;
        }
        assert_eq!(case.holder("a"), None);
    }

    #[test]
    fn it_says_why_each_other_computer_can_not_run_it() {
        let mut case = Case::new().on(&["a", "b"]).held("a", 5);
        assert_eq!(case.why("b"), None);
        assert_eq!(
            case.why("c").as_deref(),
            Some("a placement rule keeps forges off c")
        );
        case.asks("b", 5, 0, Some("its token can't be read"));
        assert_eq!(case.why("b").as_deref(), Some("its token can't be read"));
        case.asks("b", TTL, 0, None);
        assert_eq!(case.why("b").as_deref(), Some("it is not turned on there"));
        case.fleet[1].old = true;
        assert_eq!(case.why("b").as_deref(), Some("it needs the update"));
        case.link("b", Linked::Gone(secs(NOW - TTL)));
        assert_eq!(case.why("b").as_deref(), Some("it is off"));
    }

    #[test]
    fn a_credentials_refresh_follows_no_rule_for_plugins() {
        let case = Case::new().on(&["c"]);
        let question = Question {
            job: "refresh:claude",
            rules: &case.rules,
            fleet: &case.fleet,
            asked: &case.asked,
            holds: None,
            named: None,
            started: secs(0),
            now: secs(NOW),
            ttl: secs(TTL),
            steady: secs(STEADY),
        };
        assert_eq!(question.decide(Some("a")).holder.as_deref(), Some("a"));
    }
}
