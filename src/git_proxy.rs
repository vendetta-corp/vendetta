//! The worker's half of the git proxy (plugins/git-proxy/AGENTS.md): which
//! targets the `git-proxy` plugin serves the admin's git login to (each of the
//! admin's machines, and each machine of a person who takes it), and the
//! status it reports, read by `vendetta git-proxy status` and the sharing
//! catalogue. Never a token: the plugin alone holds the login.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// Where a machine sees its git proxy folder: `git.sock` and the
/// `gitconfig` the image's `/etc/gitconfig` includes.
pub const MOUNT: &str = "/run/vendetta-git";
pub const CONFIG: &str = "gitconfig";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub id: String,
    pub kind: &'static str,
    pub instance: Option<String>,
    pub machine: Option<String>,
    pub dir: PathBuf,
    /// `dir` as the target's processes see it: [`MOUNT`] in a machine.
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
            inside: MOUNT.into(),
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
                inside: MOUNT.into(),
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
    Ok(targets(
        &crate::people::connections::machines(),
        &crate::claude_proxy::served_people(&state)?,
        &crate::proxies::reported_machines(),
        &crate::people::sharing::store::read(&state)?,
    ))
}

pub fn targets_value() -> Result<Value> {
    Ok(json!({ "targets": current_targets()? }))
}

fn reports() -> &'static Mutex<Option<Value>> {
    static REPORT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    REPORT.get_or_init(Mutex::default)
}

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
pub fn report(report: Value) -> Result<bool> {
    anyhow::ensure!(valid(&report), "git_report takes {{source, targets}}");
    let mut kept = reports().lock().unwrap();
    let changed = kept.as_ref() != Some(&report);
    *kept = Some(report);
    Ok(changed)
}

/// The plugin ended: its report goes with it.
pub fn forget() -> bool {
    reports().lock().unwrap().take().is_some()
}

/// `git_login`: the latest report, or that the plugin is not running.
pub fn status() -> Value {
    match reports().lock().unwrap().clone() {
        Some(mut report) => {
            report["plugin"] = json!("running");
            report
        }
        None => json!({"source": null, "targets": [], "plugin": "unavailable"}),
    }
}

/// Whether the git proxy serves a host now: what people may take.
pub fn serving(status: &Value) -> bool {
    status["plugin"] == "running"
        && status["source"]["hosts"]
            .as_array()
            .is_some_and(|hosts| !hosts.is_empty())
}

/// `vendetta git-proxy status [--json]`.
pub fn status_command(json_output: bool) -> Result<()> {
    let client =
        vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "git-proxy-status")
            .context("The worker is not running: vendetta notify start")?;
    let status = client.call("git_login", json!({}))?;
    if json_output {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    print!("{}", describe(&status, crate::proxies::now_ms()));
    Ok(())
}

/// The status as text: the hosts, then one line per target.
pub fn describe(status: &Value, now: u64) -> String {
    let mut out = String::new();
    if status["plugin"] == "unavailable" {
        out.push_str(
            "The git proxy is not running: add [plugins.git-proxy.hosts.\"HOST\"] and restart the worker.\n",
        );
        return out;
    }
    let hosts: Vec<&str> = status["source"]["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if hosts.is_empty() {
        out.push_str("Git login: no hosts configured\n");
    } else {
        out.push_str(&format!("Git login for {}\n", hosts.join(", ")));
    }
    let targets = status["targets"].as_array().cloned().unwrap_or_default();
    if targets.is_empty() {
        out.push_str("No targets: no machines or instances use it yet.\n");
    }
    for target in targets {
        let used = target["last_used_ms"]
            .as_u64()
            .map_or("never used".to_owned(), |at| {
                format!("used {}", crate::proxies::ago(now, at))
            });
        out.push_str(&format!(
            "  {:<40} {:<8} {}, {} requests, {} refused{}\n",
            target["id"].as_str().unwrap_or("?"),
            target["state"].as_str().unwrap_or("?"),
            used,
            target["requests"].as_u64().unwrap_or(0),
            target["refused"].as_u64().unwrap_or(0),
            target["error"]
                .as_str()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(targets.iter().all(|t| t.inside == Path::new(MOUNT)));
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

    #[test]
    fn the_status_reads_as_text() {
        let now = 10_000_000;
        let status = json!({"plugin": "running", "source": {"hosts": ["git.example.dev"]},
            "targets": [{"id": "machine:groceries", "state": "active", "last_used_ms": now - 60_000,
                         "requests": 4, "refused": 1, "error": null}]});
        let text = describe(&status, now);
        assert!(
            text.starts_with("Git login for git.example.dev\n"),
            "{text}"
        );
        assert!(
            text.contains("active   used 1m ago, 4 requests, 1 refused"),
            "{text}"
        );
        assert!(describe(&json!({"plugin": "unavailable"}), now).contains("not running"));
    }
}
