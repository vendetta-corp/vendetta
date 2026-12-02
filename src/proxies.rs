//! What the admin's proxies (the Claude proxy and the git proxy) share: each
//! person's sandboxes they serve, as the person's link lists them and as the
//! person asks before a container exists.

use anyhow::Result;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};

/// A plugin's latest report, kept until the next or until the plugin ends.
pub struct Report(Mutex<Option<serde_json::Value>>);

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
