//! A place's line (`place::line`) cut to the room it has, in the one order every
//! client keeps. What says least goes first: the manager, the branch and the
//! project; then the sandbox's name, at its end; then the two computers, each in
//! its middle, as those named alike differ at their ends; and in a chat's title
//! the state word. Where even that is too long, each keeps its last letters and
//! ever fewer before them. Each client measures in its own unit.

use crate::launch::THIS_COMPUTER;
use crate::place::{Part, PartOf, at};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Letters a cut name keeps before its dots.
const SANDBOX_KEEPS: usize = 5;
const COMPUTER_KEEPS: usize = 3;
const REST_KEEPS: usize = 4;
/// A name's end longer than this is cut like one without a separator.
const LONGEST_TAIL: usize = 8;

/// A line and the room for it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Fit {
    pub parts: Vec<Part>,
    pub room: f64,
    /// How wide each character is; one that is not here is as wide as the widest.
    pub advances: BTreeMap<char, f64>,
    /// What stands before a sandbox's name: its box.
    #[serde(rename = "box")]
    pub mark: f64,
    /// What stands between two parts: " · ".
    pub between: String,
    /// A chat's title, over a message box whose line says the state too.
    pub title: bool,
}

/// The parts as they are drawn: those there is no room for left out, each
/// name cut, the texts reading so.
pub fn fit(ask: &Fit) -> Vec<Part> {
    let widest = ask.advances.values().copied().fold(0.0, f64::max);
    let other = if widest > 0.0 { widest } else { 1.0 };
    let size = |text: &str| -> f64 {
        text.chars()
            .map(|c| ask.advances.get(&c).copied().unwrap_or(other))
            .sum()
    };
    let named = ask
        .parts
        .iter()
        .take_while(|part| matches!(part.kind, PartOf::Host | PartOf::Sandbox))
        .count();
    let (names, rest) = ask.parts.split_at(named);
    let between = size(&ask.between);

    // What stands around the names, with the sandbox's state or without.
    let around = |stated: bool| -> f64 {
        names
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let word = part
                    .word
                    .as_deref()
                    .filter(|_| stated || part.kind == PartOf::Host);
                (if i > 0 { between } else { 0.0 })
                    + (if part.kind == PartOf::Sandbox {
                        ask.mark
                    } else {
                        0.0
                    })
                    + word.map_or(0.0, |word| size(" ") + size(word))
                    + part.on.as_deref().map_or(0.0, |_| size(" on "))
            })
            .sum()
    };
    let of = |kind: PartOf| names.iter().find(|part| part.kind == kind);
    let whole = Names {
        host: of(PartOf::Host).map_or("", |part| &part.name).to_owned(),
        sandbox: of(PartOf::Sandbox).map_or("", |part| &part.name).to_owned(),
        on: of(PartOf::Sandbox)
            .and_then(|part| part.on.clone())
            .unwrap_or_default(),
    };
    let cut = |stated: bool| whole.cut(ask.room - around(stated), &size);
    let mut stated = true;
    let mut drawn = cut(true);
    if !drawn.fits(ask.room - around(true), &size) && ask.title {
        stated = false;
        drawn = cut(false);
    }
    let room = ask.room - around(stated);
    if !drawn.fits(room, &size) {
        drawn = whole.shortest(room, &size);
    }

    let mut left = room - drawn.size(&size);
    let mut parts: Vec<Part> = names
        .iter()
        .map(|part| {
            let mut part = part.clone();
            match part.kind {
                PartOf::Sandbox => {
                    part.name = drawn.sandbox.clone();
                    part.on = part.on.is_some().then(|| drawn.on.clone());
                    part.word = part.word.filter(|_| stated);
                }
                _ => part.name = drawn.host.clone(),
            }
            part
        })
        .collect();
    if drawn == whole {
        for part in rest {
            left -= if parts.is_empty() { 0.0 } else { between };
            let name = cut_end(&part.name, left, REST_KEEPS, &size);
            left -= size(&name);
            if left < 0.0 {
                break;
            }
            let last = name != part.name;
            parts.push(Part {
                name,
                ..part.clone()
            });
            if last {
                break;
            }
        }
    }
    for part in &mut parts {
        part.text = at(part.name.clone(), part.word.as_deref(), part.on.as_deref());
    }
    parts
}

/// A computer's name in at most `room` cells, cut in its middle: "rack-2…-node-a",
/// and "rack…-a" where there is no room for that much of its end.
pub fn computer(name: &str, room: usize) -> String {
    let cut = |tail| cut_middle(name, room as f64, COMPUTER_KEEPS, tail, &cells);
    let telling = cut(Tail::Telling);
    if cells(&telling) <= room as f64 {
        telling
    } else {
        cut(Tail::Last)
    }
}

/// What stays of a name's end when its middle is cut.
#[derive(Clone, Copy)]
enum Tail {
    /// Its last part of more than a letter: "-node-a", "-01".
    Telling,
    /// Its last part, however short: "-a".
    Last,
}

/// How wide a terminal draws `text`, near enough: names are plain letters.
pub fn cells(text: &str) -> f64 {
    text.chars().count() as f64
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Names {
    host: String,
    sandbox: String,
    on: String,
}

impl Names {
    fn size(&self, size: &impl Fn(&str) -> f64) -> f64 {
        size(&self.host) + size(&self.sandbox) + size(&self.on)
    }

    fn fits(&self, room: f64, size: &impl Fn(&str) -> f64) -> bool {
        self.size(size) <= room
    }

    fn cut(&self, room: f64, size: &impl Fn(&str) -> f64) -> Self {
        let mut names = self.clone();
        names.sandbox = cut_end(
            &self.sandbox,
            room - size(&self.host) - size(&self.on),
            SANDBOX_KEEPS,
            size,
        );
        names.cut_computers(self, room, COMPUTER_KEEPS, Tail::Telling, size);
        names
    }

    /// The last there is to give: the computers end in their last part alone,
    /// and the sandbox's name goes down to a letter; then so do they.
    fn shortest(&self, room: f64, size: &impl Fn(&str) -> f64) -> Self {
        let mut names = self.clone();
        for keeps in [COMPUTER_KEEPS, 1] {
            let least = |name: &str| size(&cut_middle(name, 0.0, keeps, Tail::Last, size));
            let left = room - least(&self.host) - least(&self.on);
            let sandbox = |letters| cut_end(&self.sandbox, 0.0, letters, size);
            names.sandbox = (1..=SANDBOX_KEEPS)
                .rev()
                .map(sandbox)
                .find(|name| size(name) <= left)
                .unwrap_or_else(|| sandbox(1));
            names.cut_computers(self, room, keeps, Tail::Last, size);
            if names.fits(room, size) {
                break;
            }
        }
        names
    }

    /// Both computers in what the sandbox's name leaves, alike: a short one
    /// stays whole, and the other takes what it does not need.
    fn cut_computers(
        &mut self,
        whole: &Self,
        room: f64,
        keeps: usize,
        tail: Tail,
        size: &impl Fn(&str) -> f64,
    ) {
        let left = room - size(&self.sandbox);
        let half = (left / 2.0).max(left - size(&whole.on));
        self.host = cut_middle(&whole.host, half, keeps, tail, size);
        self.on = cut_middle(&whole.on, left - size(&self.host), keeps, tail, size);
        self.host = cut_middle(&whole.host, left - size(&self.on), keeps, tail, size);
    }
}

/// Words of ours that stand where a name would: they are never cut.
fn is_words(name: &str) -> bool {
    [THIS_COMPUTER, "new sandbox"]
        .iter()
        .any(|words| name.eq_ignore_ascii_case(words))
}

/// `name` in `room`, or as near as `keeps` letters come, cut at its end: "groce…".
fn cut_end(name: &str, room: f64, keeps: usize, size: &impl Fn(&str) -> f64) -> String {
    shorten(name, "", room, keeps, size)
}

/// The same cut in its middle: "worksh…-01", "rack-2…-node-a".
fn cut_middle(
    name: &str,
    room: f64,
    keeps: usize,
    tail: Tail,
    size: &impl Fn(&str) -> f64,
) -> String {
    let (least, without) = match tail {
        Tail::Telling => (3, 4),
        Tail::Last => (2, 2),
    };
    let chars: Vec<char> = name.chars().collect();
    let long = chars.len();
    let tail = chars
        .iter()
        .enumerate()
        .rev()
        .find(|(i, c)| !c.is_alphanumeric() && long - i >= least)
        .map(|(i, _)| long - i)
        .filter(|tail| *tail <= LONGEST_TAIL)
        .unwrap_or(without)
        .min(long);
    let tail: String = chars[long - tail..].iter().collect();
    shorten(name, &tail, room, keeps, size)
}

fn shorten(name: &str, tail: &str, room: f64, keeps: usize, size: &impl Fn(&str) -> f64) -> String {
    let chars: Vec<char> = name.chars().collect();
    let most = chars.len().saturating_sub(tail.chars().count() + 1);
    if size(name) <= room || most <= keeps || is_words(name) {
        return name.to_owned();
    }
    let cut = |head: usize| {
        let head: String = chars[..head].iter().collect();
        let head = head.trim_end_matches(|c: char| !c.is_alphanumeric());
        format!("{head}\u{2026}{tail}")
    };
    (keeps..most)
        .rev()
        .map(cut)
        .find(|cut| size(cut) <= room)
        .unwrap_or_else(|| cut(keeps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::{Facts, line};
    use vendetta_app_wire::SandboxState;

    const DESK: &str = "workshop-downstairs-linux-01";
    const LAB: &str = "rack-2-east-basement-node-a";

    fn drawn(facts: &Facts, room: usize, title: bool) -> String {
        let parts = fit(&Fit {
            parts: line(facts),
            room: room as f64,
            between: " · ".into(),
            title,
            ..Fit::default()
        });
        let texts: Vec<String> = parts.into_iter().map(|part| part.text).collect();
        texts.join(" · ")
    }

    fn facts(host: &str, sandbox: &str, on: &str) -> Facts {
        Facts {
            host: Some(host.into()),
            sandbox: Some(sandbox.into()),
            sandbox_host: Some(on.into()),
            ..Facts::default()
        }
    }

    #[test]
    fn the_end_of_the_line_goes_first_then_the_sandbox_then_the_computers() {
        let all = Facts {
            project: Some("shop".into()),
            branch: Some("meal-plan".into()),
            manager: Some("Docs lead".into()),
            ..facts(DESK, "groceries-planner", LAB)
        };
        let whole = format!("{DESK} · groceries-planner on {LAB} · shop · meal-plan");
        for (room, reads) in [
            (200, format!("{whole} · under Docs lead")),
            (111, format!("{whole} · under Doc…")),
            (103, whole),
            (
                97,
                format!("{DESK} · groceries-planner on {LAB} · shop · meal-pl…"),
            ),
            (90, format!("{DESK} · groceries-planner on {LAB} · shop")),
            (79, format!("{DESK} · groceries-planner on {LAB}")),
            (78, format!("{DESK} · groceries-plann… on {LAB}")),
            (68, format!("{DESK} · groce… on {LAB}")),
            (
                60,
                "workshop-downstairs…-01 · groce… on rack-2-east-base…-node-a".to_owned(),
            ),
            (
                44,
                "workshop-do…-01 · groce… on rack-2-e…-node-a".to_owned(),
            ),
            (31, "wor…-01 · groce… on rac…-node-a".to_owned()),
            // Shorter than that, only what tells the computers apart stays.
            (30, "work…-01 · groce… on rack-2…-a".to_owned()),
            (24, "wor…-01 · gro… on rac…-a".to_owned()),
            (18, "w…-01 · g… on r…-a".to_owned()),
        ] {
            assert_eq!(drawn(&all, room, false), reads, "{room}");
        }
    }

    #[test]
    fn the_state_goes_last_and_only_from_a_title() {
        let stopped = Facts {
            sandbox_state: SandboxState::Stopped,
            ..facts("desk", "garden", "lab")
        };
        assert_eq!(drawn(&stopped, 28, true), "desk · garden stopped on lab");
        assert_eq!(drawn(&stopped, 27, true), "desk · garden on lab");
        assert_eq!(drawn(&stopped, 27, false), "desk · gard… stopped on lab");
        let long = Facts {
            sandbox_state: SandboxState::Stopped,
            ..facts(DESK, "garden-irrigation", LAB)
        };
        assert_eq!(
            drawn(&long, 39, true),
            "wor…-01 · garde… stopped on rac…-node-a"
        );
        assert_eq!(
            drawn(&long, 38, true),
            "workshop…-01 · garde… on rack…-node-a"
        );
        assert_eq!(drawn(&long, 30, false), "wor…-01 · g… stopped on rac…-a");
    }

    #[test]
    fn our_own_words_and_short_names_are_never_cut() {
        assert_eq!(
            drawn(&facts(THIS_COMPUTER, "new sandbox", LAB), 44, false),
            "This computer · new sandbox on rack…-node-a"
        );
        assert_eq!(
            drawn(&facts("attic", "garden", "garage"), 24, false),
            "attic · garden on garage"
        );
        assert_eq!(computer("lab", 1), "lab");
        assert_eq!(computer("refrigerator", 9), "refr…ator");
        assert_eq!(computer(LAB, 14), "rack-2…-node-a");
        // Too narrow for that: what tells it from "-node-b" still shows.
        assert_eq!(computer(LAB, 7), "rack…-a");
        assert_eq!(computer("workshop-linux-02", 7), "wor…-02");
    }

    #[test]
    fn each_client_measures_in_its_own_unit() {
        let ask = |room: f64| {
            let json = serde_json::json!({
                "parts": line(&facts("desk", "groceries", "lab")),
                "room": room, "box": 15, "between": " · ",
                "advances": {"i": 3, "m": 9},
            });
            fit(&serde_json::from_value(json).unwrap())
                .iter()
                .map(|part| part.text.clone())
                .collect::<Vec<_>>()
                .join(" · ")
        };
        // 22 characters of 9, one of 3, and the box.
        assert_eq!(ask(216.0), "desk · groceries on lab");
        assert_eq!(ask(215.0), "desk · groceri… on lab");
    }
}
