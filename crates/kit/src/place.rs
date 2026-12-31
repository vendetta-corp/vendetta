//! Where an agent runs, as the apps name it (#381): the worker it runs on, as
//! every endpoint of a coordinator's fleet names its chats, and the project
//! sandbox it runs in. Off a coordinator a chat names no worker: a single host
//! goes unnamed, and only a sandbox shows. `line` is the whole line a row, a
//! chat's title and a card carry: host, sandbox, project, branch, manager.

use serde::{Deserialize, Serialize};
use vendetta_app_wire::GroupMember;

/// The place a chat row shows before its folder: `arch`, `arch/home` for a
/// sandbox on a worker, `home` for one off a coordinator; none for a host's
/// own agent off a coordinator.
#[cfg_attr(feature = "ffi", uniffi::export(name = "place_short"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = placeShort))]
pub fn short(worker: Option<String>, sandbox: Option<String>) -> Option<String> {
    match (named(worker), named(sandbox)) {
        (Some(worker), Some(sandbox)) => Some(format!("{worker}/{sandbox}")),
        (worker, sandbox) => worker.or(sandbox),
    }
}

/// The place a chat's header and details show, and search matches:
/// `arch`, `arch · sandbox home`, `sandbox home`; none as [`short`].
#[cfg_attr(feature = "ffi", uniffi::export(name = "place_full"))]
#[cfg_attr(feature = "wasm", wasm_bindgen::prelude::wasm_bindgen(js_name = placeFull))]
pub fn full(worker: Option<String>, sandbox: Option<String>) -> Option<String> {
    match (named(worker), named(sandbox)) {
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
    /// Why the sandbox is down: "stopped", "missing".
    pub sandbox_down: Option<String>,
    /// Left out where a heading already names it.
    pub project: Option<String>,
    /// Whose project it is, in one shared with this person.
    pub shared_by: Option<String>,
    pub branch: Option<String>,
    /// Its manager's name, where the line has room to say it.
    pub manager: Option<String>,
    /// A group chat's: it runs nowhere, and its line names who is in it.
    pub members: Option<Vec<GroupMember>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PartOf {
    Host,
    Sandbox,
    Project,
    Branch,
    Manager,
    /// A group's agents.
    Agents,
}

/// One piece of the line, in the order it reads; a line short of width gives
/// up the last first, the host never.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub kind: PartOf,
    pub text: String,
    /// It says something is wrong: an unreachable host, a stopped sandbox.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub down: bool,
}

/// Branches that say nothing: the one everything starts from.
const DEFAULT_BRANCHES: [&str; 4] = ["main", "master", "trunk", "HEAD"];

/// Where an agent runs and on what, as one line: "arch · vendetta · fix-login",
/// "arch offline · vendetta", "mini · home stopped · shop · under Docs lead". A
/// project named as its sandbox is said once, and one of someone else's says
/// whose it is where the host doesn't: "groceries · Ana".
pub fn line(facts: &Facts) -> Vec<Part> {
    if let Some(members) = &facts.members {
        let names: Vec<&str> = (members.iter().filter(|member| !member.left))
            .map(|member| member.name.as_str())
            .collect();
        let text = named(Some(crate::group::title_of(&names)));
        return vec![Part {
            kind: PartOf::Agents,
            text: text.unwrap_or_else(|| "No agents".into()),
            down: false,
        }];
    }
    let mut parts = Vec::new();
    let mut add = |kind, text: Option<String>, down| {
        if let Some(text) = text {
            parts.push(Part { kind, text, down });
        }
    };
    let host = named(facts.host.clone());
    let sharer = named(facts.shared_by.clone()).filter(|name| host.as_ref() != Some(name));
    add(
        PartOf::Host,
        host.map(|name| {
            if facts.away {
                format!("{name} offline")
            } else {
                name
            }
        }),
        facts.away,
    );
    let down = named(facts.sandbox_down.clone());
    let sandbox = named(facts.sandbox.clone());
    let project = named(facts.project.clone()).and_then(|name| {
        let own = (sandbox.as_ref() != Some(&name)).then_some(name);
        let said: Vec<String> = own.into_iter().chain(sharer).collect();
        named(Some(said.join(" · ")))
    });
    let sandbox = sandbox.map(|name| match &down {
        Some(why) => format!("{name} {why}"),
        None => name,
    });
    add(PartOf::Sandbox, sandbox, down.is_some());
    add(PartOf::Project, project, false);
    let branch =
        named(facts.branch.clone()).filter(|name| !DEFAULT_BRANCHES.contains(&name.as_str()));
    add(PartOf::Branch, branch, false);
    let manager = named(facts.manager.clone()).map(|name| format!("under {name}"));
    add(PartOf::Manager, manager, false);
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
        assert_eq!(short(s("arch"), None), s("arch"));
        assert_eq!(full(s("arch"), None), s("arch"));
        assert_eq!(short(s("arch"), s("home")), s("arch/home"));
        assert_eq!(full(s("arch"), s("home")), s("arch · sandbox home"));
        // Off a coordinator: the sandbox alone, and a host's own agent unnamed.
        assert_eq!(short(None, s("home")), s("home"));
        assert_eq!(full(None, s("home")), s("sandbox home"));
        assert_eq!(short(None, None), None);
        assert_eq!(full(s(" "), s("")), None);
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
    fn a_groups_line_names_who_is_in_it() {
        let member = |name: &str, left| GroupMember {
            name: name.into(),
            left,
            ..GroupMember::default()
        };
        let group = |members| Facts {
            host: s("arch"),
            members: Some(members),
            ..Facts::default()
        };
        let members = vec![
            member("Ana", false),
            member("Cy", true),
            member("Bo", false),
        ];
        assert_eq!(read(group(members)), "Ana, Bo");
        assert_eq!(read(group(vec![member("Cy", true)])), "No agents");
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
