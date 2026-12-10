//! The worker's half of the git proxy (plugins/git-proxy/AGENTS.md): which
//! targets the `git-proxy` plugin serves the admin's git login to (each of the
//! admin's sandboxes, and each sandbox of a person who takes it), and the
//! status it reports, read by `vendetta git-proxy status` and the sharing
//! catalogue. Never a token: the plugin alone holds the login.

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use std::path::PathBuf;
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

/// Every target: the admin's sandboxes, and each person's reported sandbox
/// the resolver gives Git.
pub fn targets(
    sandboxes: &[(String, PathBuf)],
    people: &[String],
    reported: &crate::proxies::Reported,
    store: &crate::people::sharing::Store,
) -> Vec<Target> {
    crate::proxies::Proxy::Git
        .sandbox_targets(sandboxes, people, reported)
        .into_iter()
        .filter(|target| {
            target.instance.is_none()
                || crate::people::sharing::resolve::resolve_in(store, &target.project())
                    .iter()
                    .any(|item| item.what == crate::people::sharing::What::Git)
        })
        .map(|target| Target {
            id: target.id,
            kind: "sandbox",
            instance: target.instance,
            sandbox: Some(target.sandbox),
            dir: target.dir,
            inside: LINK.into(),
        })
        .collect()
}

/// The worker's current targets: none on a person's.
pub fn current_targets() -> Result<Vec<Target>> {
    if vendetta_base::settings::person::is_person() {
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
    if vendetta_base::proxies::git() {
        let dir = vendetta_base::proxies::dir();
        targets.push(Target {
            id: vendetta_base::proxies::HOST.into(),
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

vendetta_instance::instance_local! {
    static REPORT: crate::proxies::Report = crate::proxies::Report::new();
}

/// A report's shape, checked before it is kept: the hosts it serves and the
/// targets, with nothing beside the fields the status shows.
fn valid(report: &Value) -> bool {
    let source_ok = |source: &Value| {
        crate::proxies::only(source, &["hosts"])
            && source["hosts"].as_array().is_some_and(|hosts| {
                hosts.len() <= 64
                    && hosts.iter().all(|host| {
                        host.as_str().is_some_and(|host| {
                            host.len() <= 253 && !host.contains(char::is_control)
                        })
                    })
            })
    };
    crate::proxies::valid_report(
        report,
        "source",
        source_ok,
        4096,
        &[
            "id",
            "kind",
            "instance",
            "sandbox",
            "state",
            "last_used_ms",
            "requests",
            "refused",
            "error",
        ],
    )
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
    use std::{collections::BTreeMap, path::Path};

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
