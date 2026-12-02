//! The worker's half of the git proxy (plugins/git-proxy/AGENTS.md): which
//! targets the `git-proxy` plugin serves the admin's git login to (each of the
//! admin's sandboxes, and each sandbox of a person who takes it), and the
//! status it reports, read by `vendetta git-proxy status` and the sharing
//! catalogue. Never a token: the plugin alone holds the login.

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::ui::{GitReport, GitStatus, GitTarget, GitTargetList, PluginState};

/// Where a sandbox sees its git proxy folder: the `gitconfig` the image's
/// `/etc/gitconfig` includes.
pub const MOUNT: &str = "/run/vendetta-git";
/// Where a sandbox reaches its `git.sock`: its link serves it there
/// (`people::sandboxes::sockets`).
pub const LINK: &str = "/run/vendetta-link/git";
pub const CONFIG: &str = "gitconfig";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub id: String,
    pub kind: &'static str,
    pub instance: Option<String>,
    pub sandbox: Option<String>,
    pub dir: PathBuf,
    /// Where the target's processes reach the sockets in `dir`: [`LINK`]
    /// in a sandbox, whose link serves them there.
    pub inside: PathBuf,
}

/// An admin sandbox's git target folder: `<state>/sandboxes/NAME/git`.
pub fn sandbox_dir(sandbox_directory: &Path) -> PathBuf {
    sandbox_directory.join("git")
}

/// A person's sandbox's git target folder, in the admin's state directory.
pub fn person_sandbox_dir(person: &str, sandbox: &str) -> PathBuf {
    crate::people::person::git_target(
        &crate::people::person::root(&vendetta_protocol::state_directory(), person),
        sandbox,
    )
}

/// A sandbox's git target folder on this side: the admin's under its sandbox
/// folder; a person's in their folder, always, served while the admin's
/// resolver gives it Git.
pub fn sandbox_target_dir(sandbox_directory: &Path, sandbox: &str) -> Option<PathBuf> {
    match crate::people::person::current() {
        Some(person) => Some(person.git_target(sandbox)),
        None => Some(sandbox_dir(sandbox_directory)),
    }
}

/// Every target: the admin's sandboxes, and each person's reported sandbox
/// the resolver gives Git.
pub fn targets(
    sandboxes: &[(String, PathBuf)],
    people: &[String],
    reported: &crate::proxies::Reported,
    store: &crate::people::sharing::Store,
) -> Vec<Target> {
    let mut targets = Vec::new();
    for (name, directory) in sandboxes {
        targets.push(Target {
            id: format!("sandbox:{name}"),
            kind: "sandbox",
            instance: None,
            sandbox: Some(name.clone()),
            dir: sandbox_dir(directory),
            inside: LINK.into(),
        });
    }
    for person in people {
        for sandbox in reported.get(person).into_iter().flatten() {
            let project = crate::people::sharing::To::Project {
                owner: Some(person.clone()),
                name: sandbox.clone(),
            };
            let given = crate::people::sharing::resolve::resolve_in(store, &project)
                .iter()
                .any(|item| item.what == crate::people::sharing::What::Git);
            if !given {
                continue;
            }
            targets.push(Target {
                id: format!("instance:{person}/sandbox:{sandbox}"),
                kind: "sandbox",
                instance: Some(person.clone()),
                sandbox: Some(sandbox.clone()),
                dir: person_sandbox_dir(person, sandbox),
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
        &crate::people::connections::sandboxes(),
        &crate::claude_proxy::served_people(&state)?,
        &crate::proxies::reported_sandboxes(),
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
            sandbox: None,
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
            sandbox: target.sandbox,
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
                                | "sandbox"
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
    fn targets_cover_sandboxes_and_the_sandboxes_of_people_who_take_it() {
        let sandboxes = vec![(
            "groceries".to_owned(),
            PathBuf::from("/s/sandboxes/groceries"),
        )];
        let mut reported = BTreeMap::new();
        reported.insert("ana".to_owned(), vec!["shop".to_owned()]);
        // Not given Git: none.
        reported.insert("bo".to_owned(), vec!["lab".to_owned()]);
        let mut store = crate::people::sharing::Store::default();
        store.add(crate::people::sharing::Entry::parse("person:ana", "git").unwrap());
        let people = ["ana".to_owned(), "bo".to_owned()];
        let targets = targets(&sandboxes, &people, &reported, &store);
        let ids: Vec<_> = targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["sandbox:groceries", "instance:ana/sandbox:shop"]);
        assert_eq!(targets[0].dir, Path::new("/s/sandboxes/groceries/git"));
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
                          "targets": [{"id": "sandbox:m", "kind": "sandbox", "instance": null, "sandbox": "m",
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
