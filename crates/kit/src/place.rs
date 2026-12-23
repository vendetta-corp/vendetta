//! Where an agent runs, as the apps name it (#381): the worker it runs on, as
//! every endpoint of a coordinator's fleet names its chats, and the project
//! sandbox it runs in. Off a coordinator a chat names no worker: a single host
//! goes unnamed, and only a sandbox shows. `line` is the whole line a row, a
//! chat's title and a card carry: host, sandbox, project, branch, manager.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::SandboxState;

/// The place a terminal row shows before its folder: `arch`, `arch/home` for a
/// sandbox on a worker, `home` for one off a coordinator, `arch/home on lab`
/// for one on another host; none for a host's own agent off a coordinator. The
/// names share `room` cells, each cut in its middle.
pub fn short(
    worker: Option<String>,
    sandbox: Option<String>,
    on: Option<String>,
    room: usize,
) -> Option<String> {
    let on = named(on);
    let names = [named(worker), named(sandbox), on.clone()];
    let lengths = names
        .clone()
        .map(|name| name.map_or(0, |name| name.chars().count()));
    let widths = if on.is_some() {
        shares(&lengths, room.saturating_sub("/ on ".len()))
    } else {
        lengths.to_vec()
    };
    let cut = |at: usize| {
        names[at]
            .as_deref()
            .map(|name| cut_middle(name, widths[at]))
    };
    let place = match (cut(0), cut(1)) {
        (Some(worker), Some(sandbox)) => format!("{worker}/{sandbox}"),
        (worker, sandbox) => worker.or(sandbox)?,
    };
    Some(at(place, None, cut(2).as_deref()))
}

/// The place a chat's header and details show, and search matches:
/// `arch`, `arch · sandbox home`, `arch · sandbox home on lab`, `sandbox home`; none as [`short`].
#[cfg_attr(feature = "ffi", uniffi::export(name = "place_full"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = placeFull))]
pub fn full(worker: Option<String>, sandbox: Option<String>, on: Option<String>) -> Option<String> {
    let sandbox = named(sandbox).map(|name| at(name, None, named(on).as_deref()));
    match (named(worker), sandbox) {
        (Some(worker), Some(sandbox)) => Some(format!("{worker} · sandbox {sandbox}")),
        (Some(worker), None) => Some(worker),
        (None, Some(sandbox)) => Some(format!("sandbox {sandbox}")),
        (None, None) => None,
    }
}

/// What a chat's line is made of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Facts {
    pub host: Option<String>,
    /// The host can't be reached.
    pub away: bool,
    pub sandbox: Option<String>,
    /// Its state in a word while it is not running: "stopped", "starting".
    pub sandbox_down: Option<String>,
    /// The computer or cluster the sandbox is on, where that is not the host.
    pub sandbox_host: Option<String>,
    /// Left out where a heading already names it.
    pub project: Option<String>,
    /// Whose project it is, in one shared with this person.
    pub shared_by: Option<String>,
    pub branch: Option<String>,
    /// Its manager's name, where the line has room to say it.
    pub manager: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PartOf {
    Host,
    Sandbox,
    Project,
    Branch,
    Manager,
}

/// One piece of the line, in the order it reads; a line short of width gives
/// up the last first, the host never. Once a sandbox says what it is `on`, the
/// names of the host, the sandbox and that computer are all kept: each is cut
/// in its middle, the longest first, as names alike tell apart by their ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub kind: PartOf,
    /// All of it: "garden stopped on lab".
    pub text: String,
    /// Its name alone, the state it is in, and what a sandbox is on.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// It says something is wrong: an unreachable host, a stopped sandbox. One
    /// on its way up is not.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub down: bool,
}

/// The word of a sandbox on its way up, which is nothing wrong.
pub const STARTING: &str = "starting";

/// The word for a sandbox that is not running; none for one that is.
pub fn sandbox_word(state: SandboxState) -> Option<&'static str> {
    match state {
        SandboxState::Running => None,
        SandboxState::Stopped => Some("stopped"),
        SandboxState::Unreachable => Some("unreachable"),
        SandboxState::Unavailable => Some("unavailable"),
        SandboxState::Updating => Some("updating"),
        SandboxState::Starting => Some(STARTING),
    }
}

/// "garden", "garden stopped", "garden stopped on lab".
fn at(name: String, word: Option<&str>, on: Option<&str>) -> String {
    let word = word.map(|word| format!(" {word}")).unwrap_or_default();
    let on = on.map(|on| format!(" on {on}")).unwrap_or_default();
    format!("{name}{word}{on}")
}

/// `name` in at most `width` characters, cut in its middle: "rack-2…node-a".
pub fn cut_middle(name: &str, width: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= width {
        return name.to_owned();
    }
    let kept = width.saturating_sub(1);
    let head = kept.div_ceil(2);
    let tail = &chars[chars.len() - (kept - head)..];
    chars[..head]
        .iter()
        .chain(&['\u{2026}'])
        .chain(tail)
        .collect()
}

/// The widths `names` get when they may take `room` characters in all: the
/// longest give up theirs first.
pub fn shares(names: &[usize], room: usize) -> Vec<usize> {
    let mut widest = names.iter().copied().max().unwrap_or(0);
    while widest > 1 && names.iter().map(|n| (*n).min(widest)).sum::<usize>() > room {
        widest -= 1;
    }
    names.iter().map(|n| (*n).min(widest)).collect()
}

/// Branches that say nothing: the one everything starts from.
const DEFAULT_BRANCHES: [&str; 4] = ["main", "master", "trunk", "HEAD"];

/// Where an agent runs and on what, as one line: "arch · vendetta · fix-login",
/// "arch offline · vendetta", "mini · home stopped · shop · under Docs lead",
/// "arch · home on lab". A project named as its sandbox is said once, and one of
/// someone else's says whose it is where the host doesn't: "groceries · Ana".
pub fn line(facts: &Facts) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut add = |kind, name: Option<String>, word: Option<String>, on: Option<String>| {
        if let Some(name) = name {
            parts.push(Part {
                kind,
                text: at(name.clone(), word.as_deref(), on.as_deref()),
                down: word.as_deref().is_some_and(|word| word != STARTING),
                name,
                word,
                on,
            });
        }
    };
    let host = named(facts.host.clone());
    let sharer = named(facts.shared_by.clone()).filter(|name| host.as_ref() != Some(name));
    add(
        PartOf::Host,
        host,
        facts.away.then(|| "offline".into()),
        None,
    );
    let state = named(facts.sandbox_down.clone());
    let sandbox = named(facts.sandbox.clone());
    let project = named(facts.project.clone()).and_then(|name| {
        let own = (sandbox.as_ref() != Some(&name)).then_some(name);
        let said: Vec<String> = own.into_iter().chain(sharer).collect();
        named(Some(said.join(" · ")))
    });
    add(
        PartOf::Sandbox,
        sandbox,
        state,
        named(facts.sandbox_host.clone()),
    );
    add(PartOf::Project, project, None, None);
    let branch =
        named(facts.branch.clone()).filter(|name| !DEFAULT_BRANCHES.contains(&name.as_str()));
    add(PartOf::Branch, branch, None, None);
    let manager = named(facts.manager.clone()).map(|name| format!("under {name}"));
    add(PartOf::Manager, manager, None, None);
    parts
}

fn named(name: Option<String>) -> Option<String> {
    name.map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(name: &str) -> Option<String> {
        Some(name.into())
    }

    #[test]
    fn a_place_names_its_worker_then_its_sandbox() {
        assert_eq!(short(s("arch"), None, None, 40), s("arch"));
        assert_eq!(full(s("arch"), None, None), s("arch"));
        assert_eq!(short(s("arch"), s("home"), None, 40), s("arch/home"));
        assert_eq!(
            short(s("arch"), s("home"), s("lab"), 40),
            s("arch/home on lab")
        );
        assert_eq!(
            short(
                s("workshop-linux-01"),
                s("groceries"),
                s("rack-2-node-a"),
                32
            ),
            s("work…x-01/groceries on rack…de-a")
        );
        assert_eq!(full(s("arch"), s("home"), None), s("arch · sandbox home"));
        assert_eq!(
            full(s("arch"), s("home"), s("lab")),
            s("arch · sandbox home on lab")
        );
        // Off a coordinator: the sandbox alone, and a host's own agent unnamed.
        assert_eq!(short(None, s("home"), None, 40), s("home"));
        assert_eq!(full(None, s("home"), None), s("sandbox home"));
        assert_eq!(short(None, None, None, 40), None);
        assert_eq!(full(s(" "), s(""), None), None);
    }

    fn read(facts: Facts) -> String {
        let parts: Vec<String> = line(&facts)
            .into_iter()
            .map(|p| {
                if p.down {
                    format!("!{}", p.text)
                } else {
                    p.text
                }
            })
            .collect();
        parts.join(" · ")
    }

    #[test]
    fn a_line_reads_from_the_host_to_the_manager() {
        let all = Facts {
            host: s("arch"),
            sandbox: s("home"),
            project: s("vendetta"),
            branch: s("fix-login"),
            manager: s("Docs lead"),
            ..Facts::default()
        };
        assert_eq!(
            read(all.clone()),
            "arch · home · vendetta · fix-login · under Docs lead"
        );
        let off = Facts {
            away: true,
            sandbox_down: s("stopped"),
            branch: s("main"),
            manager: None,
            ..all
        };
        assert_eq!(read(off), "!arch offline · !home stopped · vendetta");
        let own = Facts {
            host: s("arch"),
            sandbox: s("shop"),
            project: s("shop"),
            ..Facts::default()
        };
        assert_eq!(read(own), "arch · shop");
        assert_eq!(read(Facts::default()), "");
    }

    #[test]
    fn a_sandbox_host_another_computer_names_both() {
        let on_lab = Facts {
            host: s("desk"),
            sandbox: s("groceries"),
            sandbox_host: s("lab"),
            project: s("groceries"),
            branch: s("meal-plan"),
            ..Facts::default()
        };
        assert_eq!(read(on_lab.clone()), "desk · groceries on lab · meal-plan");
        let stopped = Facts {
            sandbox_down: s("stopped"),
            branch: None,
            ..on_lab.clone()
        };
        assert_eq!(read(stopped), "desk · !groceries stopped on lab");
        // On its way up is nothing wrong.
        let starting = Facts {
            sandbox_down: s("starting"),
            branch: None,
            ..on_lab
        };
        assert_eq!(read(starting), "desk · groceries starting on lab");
    }

    #[test]
    fn long_names_are_cut_in_their_middle_the_longest_first() {
        assert_eq!(cut_middle("lab", 9), "lab");
        assert_eq!(cut_middle("rack-2-east-node-a", 11), "rack-…ode-a");
        assert_eq!(shares(&[28, 4, 27], 40), [18, 4, 18]);
        assert_eq!(shares(&[4, 9, 3], 40), [4, 9, 3]);
    }

    #[test]
    fn a_shared_project_says_once_what_it_is_called_and_whose_it_is() {
        let shared = Facts {
            sandbox: s("groceries"),
            project: s("groceries"),
            shared_by: s("Ana"),
            branch: s("list"),
            ..Facts::default()
        };
        assert_eq!(read(shared.clone()), "groceries · Ana · list");
        // Out of reach its host is named by who shares it.
        let away = Facts {
            host: s("Ana"),
            away: true,
            ..shared.clone()
        };
        assert_eq!(read(away), "!Ana offline · groceries · list");
        let elsewhere = Facts {
            sandbox: s("home"),
            ..shared.clone()
        };
        assert_eq!(read(elsewhere), "home · groceries · Ana · list");
        // Under its own heading, which says whose it is, neither is said again.
        let headed = Facts {
            project: None,
            ..shared
        };
        assert_eq!(read(headed), "groceries · list");
    }
}
