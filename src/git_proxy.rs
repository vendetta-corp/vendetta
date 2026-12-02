//! The worker's half of the git proxy (plugins/git-proxy/AGENTS.md): which
//! targets the `git-proxy` plugin serves the admin's git login to (each of the
//! admin's machines, and each machine of a person who takes it), and the
//! status it reports, read by `vendetta git-proxy status` and the sharing
//! catalogue. Never a token: the plugin alone holds the login.

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::ui::{GitReport, GitStatus, GitTarget, GitTargetList, PluginState};

/// Where a machine sees its git proxy folder: the `gitconfig` the image's
/// `/etc/gitconfig` includes.
pub const MOUNT: &str = "/run/vendetta-git";
/// Where a machine reaches its `git.sock`: its link serves it there
/// (`people::machines::sockets`).
pub const LINK: &str = "/run/vendetta-link/git";
pub const CONFIG: &str = "gitconfig";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub id: String,
    pub kind: &'static str,
    pub instance: Option<String>,
    pub machine: Option<String>,
    pub dir: PathBuf,
    /// Where the target's processes reach the sockets in `dir`: [`LINK`]
    /// in a machine, whose link serves them there.
    pub inside: PathBuf,
}

/// An admin machine's git target folder: `<state>/machines/NAME/git`.
pub fn machine_dir(machine_directory: &Path) -> PathBuf {
    machine_directory.join("git")
}

/// A person's machine's git target folder, in the admin's state directory.
pub fn person_machine_dir(person: &str, machine: &str) -> PathBuf {
    crate::people::person::git_target(
        &crate::people::person::root(&vendetta_protocol::state_directory(), person),
        machine,
    )
}

/// A machine's git target folder on this side: the admin's under its machine
/// folder; a person's in their folder, always, served while the admin's
/// resolver gives it Git.
pub fn machine_target_dir(machine_directory: &Path, machine: &str) -> Option<PathBuf> {
    match crate::people::person::current() {
        Some(person) => Some(person.git_target(machine)),
        None => Some(machine_dir(machine_directory)),
    }
}

/// Every target: the admin's machines, and each person's reported machine
/// the resolver gives Git.
pub fn targets(
    machines: &[(String, PathBuf)],
    people: &[String],
    reported: &crate::proxies::Reported,
    store: &crate::people::sharing::Store,
) -> Vec<Target> {
    let mut targets = Vec::new();
    for (name, directory) in machines {
        targets.push(Target {
            id: format!("machine:{name}"),
            kind: "machine",
            instance: None,
            machine: Some(name.clone()),
            dir: machine_dir(directory),
            inside: LINK.into(),
        });
    }
    for person in people {
        for machine in reported.get(person).into_iter().flatten() {
            let project = crate::people::sharing::To::Project {
                owner: Some(person.clone()),
                name: machine.clone(),
            };
            let given = crate::people::sharing::resolve::resolve_in(store, &project)
                .iter()
                .any(|item| item.what == crate::people::sharing::What::Git);
            if !given {
                continue;
            }
            targets.push(Target {
                id: format!("instance:{person}/machine:{machine}"),
                kind: "machine",
                instance: Some(person.clone()),
                machine: Some(machine.clone()),
                dir: person_machine_dir(person, machine),
                inside: LINK.into(),
            });
        }
    }
    targets
}

/// The worker's current targets: none on a person's.
pub fn current_targets() -> Result<Vec<Target>> {
    if crate::people::person::is_person() {
        return Ok(Vec::new());
    }
    let state = vendetta_protocol::state_directory();
    let mut targets = targets(
        &crate::people::connections::machines(),
        &crate::claude_proxy::served_people(&state)?,
        &crate::proxies::reported_machines(),
        &crate::people::sharing::store::read(&state)?,
    );
    // A joined worker's coordinator runs the proxy for all of them, and for
    // its host's agents (`worker::proxies`).
    if crate::worker::proxies::git() {
        let dir = crate::worker::proxies::dir();
        targets.push(Target {
            id: crate::coordinator::proxies::HOST.into(),
            kind: "worker",
            instance: None,
            machine: None,
            inside: dir.clone(),
            dir,
        });
    }
    Ok(targets)
}

pub fn targets_value() -> Result<GitTargetList> {
    let targets = current_targets()?
        .into_iter()
        .map(|target| GitTarget {
            id: target.id,
            kind: target.kind.to_owned(),
            instance: target.instance,
            machine: target.machine,
            dir: target.dir,
            inside: target.inside,
        })
        .collect();
    Ok(GitTargetList { targets })
}

static REPORT: crate::proxies::Report = crate::proxies::Report::new();

/// A report's shape, checked before it is kept: the hosts it serves and the
/// targets, with nothing beside the fields the status shows.
fn valid(report: &Value) -> bool {
    let Some(object) = report.as_object() else {
        return false;
    };
    let source_ok = report["source"].as_object().is_some_and(|source| {
        source.keys().all(|key| key == "hosts")
            && source["hosts"].as_array().is_some_and(|hosts| {
                hosts.len() <= 64
                    && hosts.iter().all(|host| {
                        host.as_str().is_some_and(|host| {
                            host.len() <= 253 && !host.contains(char::is_control)
                        })
                    })
            })
    });
    let targets_ok = report["targets"].as_array().is_some_and(|targets| {
        targets.len() <= 4096
            && targets.iter().all(|target| {
                target.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "id" | "kind"
                                | "instance"
                                | "machine"
                                | "state"
                                | "last_used_ms"
                                | "requests"
                                | "refused"
                                | "error"
                        )
                    })
                })
            })
    });
    object.len() == 2 && source_ok && targets_ok
}

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(report: &GitReport) -> Result<bool> {
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "git_report takes {{source, targets}}");
    Ok(REPORT.keep(report))
}

/// The plugin ended: its report goes with it.
pub fn forget() -> bool {
    REPORT.forget()
}

/// `git_login`: the latest report, or that the plugin is not running.
pub fn status_answer() -> GitStatus {
    match REPORT
        .get()
        .and_then(|report| serde_json::from_value::<GitReport>(report).ok())
    {
        Some(report) => GitStatus {
            source: Some(report.source),
            targets: report.targets,
            plugin: PluginState::Running,
        },
        None => GitStatus::default(),
    }
}

/// [`status_answer`] as JSON, for the worker's own readers.
pub fn status() -> Value {
    serde_json::to_value(status_answer()).unwrap_or_default()
}

/// Whether the git proxy serves a host now: what people may take.
pub fn serving(status: &Value) -> bool {
    status["plugin"] == "running"
        && status["source"]["hosts"]
            .as_array()
            .is_some_and(|hosts| !hosts.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn targets_cover_machines_and_the_machines_of_people_who_take_it() {
        let machines = vec![(
            "groceries".to_owned(),
            PathBuf::from("/s/machines/groceries"),
        )];
        let mut reported = BTreeMap::new();
        reported.insert("ana".to_owned(), vec!["shop".to_owned()]);
        // Not given Git: none.
        reported.insert("bo".to_owned(), vec!["lab".to_owned()]);
        let mut store = crate::people::sharing::Store::default();
        store.add(crate::people::sharing::Entry::parse("person:ana", "git").unwrap());
        let people = ["ana".to_owned(), "bo".to_owned()];
        let targets = targets(&machines, &people, &reported, &store);
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["machine:groceries", "instance:ana/machine:shop"]);
        assert_eq!(targets[0].dir, Path::new("/s/machines/groceries/git"));
        assert!(
            targets[1]
                .dir
                .ends_with("vendetta/people/ana/targets/git/shop"),
            "{}",
            targets[1].dir.display()
        );
        assert!(targets.iter().all(|t| t.inside == Path::new(LINK)));
    }

    #[test]
    fn reports_are_kept_only_in_their_shape_and_never_carry_more() {
        let good = json!({"source": {"hosts": ["git.example.dev"]},
                          "targets": [{"id": "machine:m", "kind": "machine", "instance": null, "machine": "m",
                                       "state": "ready", "last_used_ms": null, "requests": 0,
                                       "refused": 0, "error": null}]});
        assert!(valid(&good));
        let mut extra = good.clone();
        extra["source"]["token"] = json!("x");
        assert!(!valid(&extra));
        let mut extra = good.clone();
        extra["targets"][0]["authorization"] = json!("x");
        assert!(!valid(&extra));
        assert!(!valid(&json!({"source": {"hosts": "x"}, "targets": []})));
        assert!(!valid(
            &json!({"source": {"hosts": []}, "targets": [], "more": 1})
        ));
    }

    #[test]
    fn it_serves_people_only_with_a_host() {
        assert!(!serving(&json!({"plugin": "unavailable"})));
        assert!(!serving(
            &json!({"plugin": "running", "source": {"hosts": []}})
        ));
        assert!(serving(
            &json!({"plugin": "running", "source": {"hosts": ["git.example.dev"]}})
        ));
    }
}
