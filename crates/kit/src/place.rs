//! Where an agent runs, as the apps name it (#381): the worker it runs on, as
//! every endpoint of a coordinator's fleet names its chats, and the project
//! sandbox it runs in. Off a coordinator a chat names no worker: a single host
//! goes unnamed, and only a sandbox shows. `line` is the whole line a row, a
//! chat's title and a card carry: host, sandbox, project, branch, manager.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::SandboxState;

/// The place a terminal row shows before its folder: `arch`, `arch/home` for a
/// sandbox on a worker, `home` for one off a coordinator, `arch/home on lab`
/// for one on another host, cut to `room` cells ([`crate::place_fit`]); none
/// for a host's own agent off a coordinator.
pub fn short(
    worker: Option<String>,
    sandbox: Option<String>,
    on: Option<String>,
    room: usize,
) -> Option<String> {
    let parts = line(&Facts {
        host: worker,
        sandbox,
        sandbox_host: on,
        ..Facts::default()
    });
    let parts = if parts.iter().any(|part| part.on.is_some()) {
        crate::place_fit::fit(&crate::place_fit::Fit {
            parts,
            room: room as f64,
            between: "/".into(),
            ..Default::default()
        })
    } else {
        parts
    };
    let texts: Vec<String> = parts.into_iter().map(|part| part.text).collect();
    (!texts.is_empty()).then(|| texts.join("/"))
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
    pub sandbox_state: SandboxState,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartOf {
    Host,
    Sandbox,
    Project,
    Branch,
    Manager,
}

/// One piece of the line, in the order it reads; a line short of width gives
/// up the last first, the host never. One whose sandbox says what it is `on`
/// is cut by [`crate::place_fit`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// on its way is not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub down: bool,
}

/// A state as the wire names it; one this kit does not know is out of reach, as
/// the agents with it are.
pub fn sandbox_state(state: &str) -> SandboxState {
    serde_json::from_value(state.into()).unwrap_or(SandboxState::Unreachable)
}

/// A sandbox that will run without anyone's help: nothing is wrong with it.
pub fn on_its_way(state: SandboxState) -> bool {
    matches!(state, SandboxState::Starting | SandboxState::Updating)
}

/// Whether a chat's sandbox keeps it read-only. A stopped one does not keep an
/// `exited` conversation so: a message starts both. Nor does one on its way
/// keep a `new` agent's: what is written waits for its start.
pub fn holds(state: SandboxState, exited: bool, new: bool) -> bool {
    match state {
        SandboxState::Running => false,
        SandboxState::Stopped => !exited,
        state => !(new && on_its_way(state)),
    }
}

/// The word for a sandbox that does not run, the same in a row, over a message
/// box and in a refusal; none for one that does. "Unreachable" is only one that
/// does not answer; one its computer can't run is "not running".
pub fn sandbox_word(state: SandboxState) -> Option<&'static str> {
    match state {
        SandboxState::Running => None,
        SandboxState::Stopped => Some("stopped"),
        SandboxState::Unreachable => Some("unreachable"),
        SandboxState::Unavailable => Some("not running"),
        SandboxState::Updating => Some("updating"),
        SandboxState::Starting => Some("starting"),
    }
}

/// "garden", "garden stopped", "garden stopped on lab".
pub(crate) fn at(name: String, word: Option<&str>, on: Option<&str>) -> String {
    let word = word.map(|word| format!(" {word}")).unwrap_or_default();
    let on = on.map(|on| format!(" on {on}")).unwrap_or_default();
    format!("{name}{word}{on}")
}

/// Branches that say nothing: the one everything starts from.
const DEFAULT_BRANCHES: [&str; 4] = ["main", "master", "trunk", "HEAD"];

/// Where an agent runs and on what, as one line: "arch · vendetta · fix-login",
/// "arch offline · vendetta", "mini · home stopped · shop · under Docs lead",
/// "arch · home on lab". A project named as its sandbox is said once, and one of
/// someone else's says whose it is where the host doesn't: "groceries · Ana".
pub fn line(facts: &Facts) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut add = |kind, name: Option<String>, word: Option<&str>, on: Option<String>| {
        if let Some(name) = name {
            parts.push(Part {
                kind,
                text: at(name.clone(), word, on.as_deref()),
                down: word.is_some()
                    && !(kind == PartOf::Sandbox && on_its_way(facts.sandbox_state)),
                name,
                word: word.map(str::to_owned),
                on,
            });
        }
    };
    let host = named(facts.host.clone());
    let sharer = named(facts.shared_by.clone()).filter(|name| host.as_ref() != Some(name));
    add(PartOf::Host, host, facts.away.then_some("offline"), None);
    let sandbox = named(facts.sandbox.clone());
    let project = named(facts.project.clone()).and_then(|name| {
        let own = (sandbox.as_ref() != Some(&name)).then_some(name);
        let said: Vec<String> = own.into_iter().chain(sharer).collect();
        named(Some(said.join(" · ")))
    });
    add(
        PartOf::Sandbox,
        sandbox,
        sandbox_word(facts.sandbox_state),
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
            s("worksh…-01/groce… on rac…-node-a")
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
            sandbox_state: SandboxState::Stopped,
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
            sandbox_state: SandboxState::Stopped,
            branch: None,
            ..on_lab.clone()
        };
        assert_eq!(read(stopped), "desk · !groceries stopped on lab");
        // Its computer answers and can't run it: that is not "unreachable".
        let broken = Facts {
            sandbox_state: SandboxState::Unavailable,
            branch: None,
            ..on_lab.clone()
        };
        assert_eq!(read(broken), "desk · !groceries not running on lab");
        // On its way is nothing wrong.
        for (state, reads) in [
            (SandboxState::Starting, "desk · groceries starting on lab"),
            (SandboxState::Updating, "desk · groceries updating on lab"),
        ] {
            let coming = Facts {
                sandbox_state: state,
                branch: None,
                ..on_lab.clone()
            };
            assert_eq!(read(coming), reads);
        }
    }

    #[test]
    fn a_chat_is_read_only_while_its_sandbox_takes_nothing() {
        use SandboxState::*;
        // An ended conversation's message starts a stopped sandbox, and no other.
        assert!(!holds(Stopped, true, false) && holds(Stopped, false, false));
        for state in [Unreachable, Unavailable, Updating, Starting] {
            assert!(holds(state, true, false) && holds(state, false, false));
        }
        assert!(!holds(Starting, false, true) && holds(Unavailable, false, true));
        assert!(!holds(Running, false, false));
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
