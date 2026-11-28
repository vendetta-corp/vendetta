//! Where a declared agent runs (docs/dev/projects.md): on one of the places
//! its project has a checkout, chosen by its `on` selector, else the
//! project's default place. A choice sticks across restarts until its place is
//! gone or the selector no longer matches it.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

/// What an agent's `on` asks of a place: every key given must match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

const OSES: [&str; 2] = ["linux", "macos"];
const MAX_NAME: usize = 64;

fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Selector {
    pub fn check(&self, what: &str) -> Result<()> {
        ensure!(
            self.os.is_some() || self.tag.is_some() || self.machine.is_some(),
            "{what}'s on names nothing: give os, tag, or machine"
        );
        if let Some(os) = &self.os {
            ensure!(
                OSES.contains(&os.as_str()),
                "{what}'s on.os is linux or macos"
            );
        }
        for (key, value) in [("tag", &self.tag), ("machine", &self.machine)] {
            if let Some(value) = value {
                ensure!(
                    plain(value),
                    "{what}'s on.{key} is 1 to {MAX_NAME} letters, digits, '.', '_', or '-'"
                );
            }
        }
        Ok(())
    }

    pub fn matches(&self, place: &Candidate) -> bool {
        self.os.as_ref().is_none_or(|os| *os == place.os)
            && self.tag.as_ref().is_none_or(|tag| place.tags.contains(tag))
            && self
                .machine
                .as_ref()
                .is_none_or(|name| *name == place.place || place.alias.as_ref() == Some(name))
    }

    /// What it asks, as the owner reads it: `os = "linux", tag = "gpu"`.
    pub fn describe(&self) -> String {
        [
            ("os", &self.os),
            ("tag", &self.tag),
            ("machine", &self.machine),
        ]
        .into_iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key} = \"{value}\"")))
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// A selector's identity, kept with a placement to tell when it changed.
pub fn digest(on: Option<&Selector>) -> String {
    on.map(Selector::describe).unwrap_or_default()
}

/// A place the project has a checkout on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    /// `host` or a machine's name.
    pub place: String,
    /// The checkout its agents run in, as the place sees it.
    pub root: String,
    pub os: String,
    pub tags: Vec<String>,
    /// With a coordinator, how the other workers name this worker's own
    /// place (`WORKER`, `WORKER/MACHINE`): a selector's `machine` may name it so.
    pub alias: Option<String>,
}

/// The places one project's agents can run on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub candidates: Vec<Candidate>,
    /// The project's default place, for an agent with no `on`.
    pub default: String,
}

/// Where a declared agent was placed, kept with its binding.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub place: String,
    pub root: String,
    /// The [`digest`] of the selector it was placed by.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub selector: String,
}

impl Places {
    fn holds(&self, placed: &Placed) -> bool {
        self.candidates
            .iter()
            .any(|c| c.place == placed.place && c.root == placed.root)
    }
}

/// Where an agent runs now: its placement kept while its place is there and
/// its selector is as it was, or matches it still; else the default place
/// for no selector, or a random match (`pick(n)` is an index below `n`).
/// `None`: no place matches, and it waits for one.
pub fn decide(
    current: Option<&Placed>,
    on: Option<&Selector>,
    places: &Places,
    pick: impl FnOnce(usize) -> usize,
) -> Option<Placed> {
    let selector = digest(on);
    if let Some(current) = current.filter(|current| places.holds(current)) {
        let candidate = places
            .candidates
            .iter()
            .find(|c| c.place == current.place && c.root == current.root);
        let still = current.selector == selector
            || candidate.is_some_and(|c| on.is_none_or(|on| on.matches(c)));
        if still {
            return Some(Placed {
                selector,
                ..current.clone()
            });
        }
    }
    let placed = |candidate: &Candidate| Placed {
        place: candidate.place.clone(),
        root: candidate.root.clone(),
        selector: selector.clone(),
    };
    match on {
        None => places
            .candidates
            .iter()
            .find(|c| c.place == places.default)
            .or_else(|| places.candidates.first())
            .map(placed),
        Some(on) => {
            let matching: Vec<&Candidate> =
                places.candidates.iter().filter(|c| on.matches(c)).collect();
            if matching.is_empty() {
                return None;
            }
            let index = pick(matching.len()).min(matching.len() - 1);
            Some(placed(matching[index]))
        }
    }
}

/// A random index below `n`.
pub fn random(n: usize) -> usize {
    let bytes = vendetta_protocol::process::uuid().unwrap_or_default();
    let seed = bytes.bytes().fold(0u64, |seed, byte| {
        seed.wrapping_mul(31).wrapping_add(u64::from(byte))
    });
    (seed % n.max(1) as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        let place = |place: &str, os: &str, tags: &[&str]| Candidate {
            place: place.into(),
            root: format!("/{place}/repo"),
            os: os.into(),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            alias: None,
        };
        Places {
            candidates: vec![
                place("host", "macos", &["laptop"]),
                place("lab", "linux", &["gpu"]),
                place("farm", "linux", &["gpu", "big"]),
            ],
            default: "host".into(),
        }
    }

    fn on(os: Option<&str>, tag: Option<&str>, machine: Option<&str>) -> Selector {
        Selector {
            os: os.map(Into::into),
            tag: tag.map(Into::into),
            machine: machine.map(Into::into),
        }
    }

    #[test]
    fn a_workers_own_place_answers_to_the_name_the_others_know_it_by() {
        let host = Candidate {
            place: "host".into(),
            root: "/b/repo".into(),
            os: "linux".into(),
            tags: Vec::new(),
            alias: Some("b".into()),
        };
        let on = |machine: &str| Selector {
            machine: Some(machine.into()),
            ..Selector::default()
        };
        assert!(on("b").matches(&host) && on("host").matches(&host));
        assert!(!on("a").matches(&host));
    }

    #[test]
    fn no_selector_runs_on_the_default_place() {
        let placed = decide(None, None, &places(), |_| unreachable!()).unwrap();
        assert_eq!(
            (placed.place.as_str(), placed.selector.as_str()),
            ("host", "")
        );
        let mut elsewhere = places();
        elsewhere.default = "lab".into();
        assert_eq!(decide(None, None, &elsewhere, |_| 0).unwrap().place, "lab");
        // A default with no checkout: the first place that has one.
        elsewhere.default = "gone".into();
        assert_eq!(decide(None, None, &elsewhere, |_| 0).unwrap().place, "host");
        assert_eq!(decide(None, None, &Places::default(), |_| 0), None);
    }

    #[test]
    fn a_selector_picks_among_matches_and_every_key_must_match() {
        let gpu = on(Some("linux"), Some("gpu"), None);
        let picks: Vec<String> = (0..2)
            .map(|n| {
                decide(None, Some(&gpu), &places(), |len| {
                    assert_eq!(len, 2);
                    n
                })
                .unwrap()
                .place
            })
            .collect();
        assert_eq!(picks, ["lab", "farm"]);
        let named = on(None, None, Some("farm"));
        assert_eq!(
            decide(None, Some(&named), &places(), |_| 0).unwrap().place,
            "farm"
        );
        assert_eq!(
            decide(
                None,
                Some(&on(Some("macos"), Some("gpu"), None)),
                &places(),
                |_| 0
            ),
            None
        );
        assert_eq!(
            decide(
                None,
                Some(&on(None, None, Some("nowhere"))),
                &places(),
                |_| 0
            ),
            None
        );
    }

    #[test]
    fn a_placement_sticks_until_its_place_is_gone_or_the_selector_moves_off_it() {
        let gpu = on(None, Some("gpu"), None);
        let first = decide(None, Some(&gpu), &places(), |_| 1).unwrap();
        assert_eq!(first.place, "farm");
        // Every later pass keeps it, whatever it would pick now.
        for _ in 0..3 {
            assert_eq!(
                decide(Some(&first), Some(&gpu), &places(), |_| 0).as_ref(),
                Some(&first)
            );
        }
        // A changed selector that still matches keeps it; one that does not moves it.
        let big = on(None, Some("big"), None);
        let kept = decide(Some(&first), Some(&big), &places(), |_| 0).unwrap();
        assert_eq!(
            (kept.place.as_str(), kept.selector.as_str()),
            ("farm", "tag = \"big\"")
        );
        let laptop = on(None, Some("laptop"), None);
        assert_eq!(
            decide(Some(&kept), Some(&laptop), &places(), |_| 0)
                .unwrap()
                .place,
            "host"
        );
        // Its machine gone: placed again among those left.
        let mut fewer = places();
        fewer.candidates.retain(|c| c.place != "farm");
        assert_eq!(
            decide(Some(&first), Some(&gpu), &fewer, |_| 0)
                .unwrap()
                .place,
            "lab"
        );
        // A placement without a selector keeps its place, default or not.
        let lab = Placed {
            place: "lab".into(),
            root: "/lab/repo".into(),
            selector: String::new(),
        };
        assert_eq!(
            decide(Some(&lab), None, &places(), |_| 0).unwrap().place,
            "lab"
        );
    }

    #[test]
    fn selectors_check_their_keys() {
        assert!(on(Some("linux"), None, None).check("a").is_ok());
        assert!(on(None, Some("gpu-1"), Some("lab.box")).check("a").is_ok());
        assert!(Selector::default().check("a").is_err());
        assert!(on(Some("windows"), None, None).check("a").is_err());
        assert!(on(None, Some("a b"), None).check("a").is_err());
        assert!(on(None, None, Some(&"x".repeat(65))).check("a").is_err());
        assert!(serde_json::from_value::<Selector>(serde_json::json!({"arch": "x"})).is_err());
        assert_eq!(
            on(Some("linux"), Some("gpu"), None).describe(),
            "os = \"linux\", tag = \"gpu\""
        );
        assert!(random(3) < 3 && random(1) == 0);
    }
}
