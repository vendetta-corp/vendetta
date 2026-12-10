//! What the admin's proxies (the Claude proxy and the git proxy) share: each
//! person's sandboxes they serve, as the person's link lists them and as the
//! person asks before a container exists.

use anyhow::Result;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// Which proxy a sandbox's target folder is for.
#[derive(Clone, Copy)]
pub enum Proxy {
    Claude,
    Git,
}

impl Proxy {
    /// An admin sandbox's target folder: `<state>/sandboxes/NAME/claude`, or `/git`.
    pub fn sandbox_dir(self, sandbox_directory: &Path) -> PathBuf {
        sandbox_directory.join(match self {
            Self::Claude => "claude",
            Self::Git => "git",
        })
    }

    /// A person's sandbox's target folder, in the admin's state directory.
    pub fn person_sandbox_dir(self, person: &str, sandbox: &str) -> PathBuf {
        let root = crate::people::person::root(&vendetta_protocol::state_directory(), person);
        match self {
            Self::Claude => crate::people::person::sandbox_target(&root, sandbox),
            Self::Git => crate::people::person::git_target(&root, sandbox),
        }
    }

    /// A sandbox's target folder on this side: the admin's under its sandbox
    /// folder; a person's in their folder, always, served what the admin's
    /// resolver gives it.
    pub fn sandbox_target_dir(self, sandbox_directory: &Path, sandbox: &str) -> Option<PathBuf> {
        Some(match (crate::people::person::current(), self) {
            (Some(person), Self::Claude) => person.sandbox_target(sandbox),
            (Some(person), Self::Git) => person.git_target(sandbox),
            (None, _) => self.sandbox_dir(sandbox_directory),
        })
    }

    /// The sandboxes a proxy may serve: the admin's, and each person's
    /// reported one, before the resolver says what each is given.
    pub fn sandbox_targets(
        self,
        sandboxes: &[(String, PathBuf)],
        people: &[String],
        reported: &Reported,
    ) -> Vec<SandboxTarget> {
        let admin = sandboxes.iter().map(|(name, directory)| SandboxTarget {
            id: format!("sandbox:{name}"),
            instance: None,
            sandbox: name.clone(),
            dir: self.sandbox_dir(directory),
        });
        let people = people.iter().flat_map(|person| {
            reported
                .get(person)
                .into_iter()
                .flatten()
                .map(move |sandbox| SandboxTarget {
                    id: format!("instance:{person}/sandbox:{sandbox}"),
                    instance: Some(person.clone()),
                    sandbox: sandbox.clone(),
                    dir: self.person_sandbox_dir(person, sandbox),
                })
        });
        admin.chain(people).collect()
    }
}

/// A sandbox a proxy may serve: `sandbox`, the admin's or `instance`'s.
pub struct SandboxTarget {
    pub id: String,
    pub instance: Option<String>,
    pub sandbox: String,
    pub dir: PathBuf,
}

impl SandboxTarget {
    /// What the resolver shares with it: its project.
    pub fn project(&self) -> crate::people::sharing::To {
        crate::people::sharing::To::Project {
            owner: self.instance.clone(),
            name: self.sandbox.clone(),
        }
    }
}

/// An object of `fields` alone.
pub fn only(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| fields.contains(&key.as_str())))
}

/// A proxy's report has the shape its status shows: `source`, which
/// `source_ok` checks, and at most `max` `targets`, each of `target_fields`
/// alone, and nothing beside.
pub fn valid_report(
    report: &Value,
    source: &str,
    source_ok: impl Fn(&Value) -> bool,
    max: usize,
    target_fields: &[&str],
) -> bool {
    report.as_object().is_some_and(|object| object.len() == 2)
        && source_ok(&report[source])
        && report["targets"].as_array().is_some_and(|targets| {
            targets.len() <= max && targets.iter().all(|target| only(target, target_fields))
        })
}

/// A plugin's latest report, kept until the next or until the plugin ends.
pub struct Report(Mutex<Option<serde_json::Value>>);

impl Default for Report {
    fn default() -> Self {
        Self::new()
    }
}

impl Report {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Keeps `report`; whether it differs from the last.
    pub fn keep(&self, report: serde_json::Value) -> bool {
        let mut kept = self.0.lock().unwrap();
        let changed = kept.as_ref() != Some(&report);
        *kept = Some(report);
        changed
    }

    /// The plugin ended: its report goes with it. Whether there was one.
    pub fn forget(&self) -> bool {
        self.0.lock().unwrap().take().is_some()
    }

    pub fn get(&self) -> Option<serde_json::Value> {
        self.0.lock().unwrap().clone()
    }
}

/// Each person's sandboxes, as their link last reported them.
pub type Reported = BTreeMap<String, Vec<String>>;

/// Each person's sandboxes: those their link last listed, and those they
/// asked for (`proxy_target`) before the container exists.
#[derive(Default)]
struct PersonSandboxes {
    listed: Reported,
    requested: Reported,
}

/// A person has at most this many sandbox targets, listed and requested
/// together.
const MAX_PERSON_SANDBOXES: usize = 16;

fn person_sandboxes() -> &'static Mutex<PersonSandboxes> {
    static SANDBOXES: OnceLock<Mutex<PersonSandboxes>> = OnceLock::new();
    SANDBOXES.get_or_init(Mutex::default)
}

fn merged(known: &PersonSandboxes) -> Reported {
    let mut merged = known.listed.clone();
    for (person, sandboxes) in &known.requested {
        let entry = merged.entry(person.clone()).or_default();
        entry.extend(sandboxes.iter().cloned());
        entry.sort();
        entry.dedup();
    }
    merged
}

/// Each person's sandboxes the admin's proxies serve: listed and requested.
/// The git proxy's targets follow them too (`crate::git_proxy`).
pub fn reported_sandboxes() -> Reported {
    merged(&person_sandboxes().lock().unwrap())
}

/// The admin's link's listing of one person's sandboxes. A requested
/// sandbox that is listed is no longer only requested. Returns whether the
/// targets changed, so the caller publishes `proxy_targets`.
pub fn set_instance_sandboxes(person: &str, mut sandboxes: Vec<String>) -> bool {
    sandboxes.retain(|sandbox| vendetta_protocol::valid_sandbox_name(sandbox));
    sandboxes.sort();
    sandboxes.dedup();
    sandboxes.truncate(MAX_PERSON_SANDBOXES);
    let mut known = person_sandboxes().lock().unwrap();
    let before = merged(&known);
    if let Some(requested) = known.requested.get_mut(person) {
        requested.retain(|sandbox| !sandboxes.contains(sandbox));
    }
    known.listed.insert(person.to_owned(), sandboxes);
    merged(&known) != before
}

/// A person asks for their sandbox's targets before the container exists
/// (the peer method `proxy_target`, on their own socket): the Claude proxy's
/// and the git proxy's. Returns whether the targets changed.
pub fn request_instance_sandbox(person: &str, sandbox: &str) -> Result<bool> {
    anyhow::ensure!(
        vendetta_protocol::valid_sandbox_name(sandbox),
        "proxy_target: {sandbox:?} is not a sandbox name"
    );
    let mut known = person_sandboxes().lock().unwrap();
    let before = merged(&known);
    let total = before.get(person).map_or(0, Vec::len);
    let already = before
        .get(person)
        .is_some_and(|sandboxes| sandboxes.iter().any(|name| name == sandbox));
    if !already {
        anyhow::ensure!(
            total < MAX_PERSON_SANDBOXES,
            "proxy_target: a person has at most {MAX_PERSON_SANDBOXES} sandboxes"
        );
        known
            .requested
            .entry(person.to_owned())
            .or_default()
            .push(sandbox.to_owned());
    }
    Ok(merged(&known) != before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn person_sandbox_reports_say_when_they_change() {
        assert!(set_instance_sandboxes(
            "test-ana",
            vec!["b".into(), "a".into()]
        ));
        assert!(!set_instance_sandboxes(
            "test-ana",
            vec!["a".into(), "b".into()]
        ));
        assert!(set_instance_sandboxes("test-ana", vec!["a".into()]));
    }

    #[test]
    fn a_person_gets_a_bounded_number_of_sandboxes() {
        let listed: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
        set_instance_sandboxes("test-many", listed);
        for i in 0..6 {
            request_instance_sandbox("test-many", &format!("r{i}")).unwrap();
        }
        // Listed and requested count together.
        let refused = request_instance_sandbox("test-many", "r6").unwrap_err();
        assert!(refused.to_string().contains("at most 16"), "{refused}");
        // One they already have is no new sandbox.
        assert!(request_instance_sandbox("test-many", "l3").is_ok());
        assert!(request_instance_sandbox("test-many", "r2").is_ok());
    }
}
