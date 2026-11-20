//! What the admin's proxies (the Claude proxy and the git proxy) share: each
//! person's machines they serve, as the person's link lists them and as the
//! person asks before a container exists, and how their status words times.

use anyhow::Result;
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};

/// Each person's machines, as their link last reported them.
pub type Reported = BTreeMap<String, Vec<String>>;

/// Each person's machines: those their link last listed, and those they
/// asked for (`proxy_target`) before the container exists.
#[derive(Default)]
struct PersonMachines {
    listed: Reported,
    requested: Reported,
}

/// A person has at most this many machine targets, listed and requested
/// together.
const MAX_PERSON_MACHINES: usize = 16;

fn person_machines() -> &'static Mutex<PersonMachines> {
    static MACHINES: OnceLock<Mutex<PersonMachines>> = OnceLock::new();
    MACHINES.get_or_init(Mutex::default)
}

fn merged(known: &PersonMachines) -> Reported {
    let mut merged = known.listed.clone();
    for (person, machines) in &known.requested {
        let entry = merged.entry(person.clone()).or_default();
        entry.extend(machines.iter().cloned());
        entry.sort();
        entry.dedup();
    }
    merged
}

/// Each person's machines the admin's proxies serve: listed and requested.
/// The git proxy's targets follow them too (`crate::git_proxy`).
pub fn reported_machines() -> Reported {
    merged(&person_machines().lock().unwrap())
}

/// The admin's link's listing of one person's machines. A requested
/// machine that is listed is no longer only requested. Returns whether the
/// targets changed, so the caller publishes `proxy_targets`.
pub fn set_instance_machines(person: &str, mut machines: Vec<String>) -> bool {
    machines.retain(|machine| vendetta_protocol::valid_machine_name(machine));
    machines.sort();
    machines.dedup();
    machines.truncate(MAX_PERSON_MACHINES);
    let mut known = person_machines().lock().unwrap();
    let before = merged(&known);
    if let Some(requested) = known.requested.get_mut(person) {
        requested.retain(|machine| !machines.contains(machine));
    }
    known.listed.insert(person.to_owned(), machines);
    merged(&known) != before
}

/// A person asks for their machine's targets before the container exists
/// (the peer method `proxy_target`, on their own socket): the Claude proxy's
/// and the git proxy's. Returns whether the targets changed.
pub fn request_instance_machine(person: &str, machine: &str) -> Result<bool> {
    anyhow::ensure!(
        vendetta_protocol::valid_machine_name(machine),
        "proxy_target: {machine:?} is not a machine name"
    );
    let mut known = person_machines().lock().unwrap();
    let before = merged(&known);
    let total = before.get(person).map_or(0, Vec::len);
    let already = before
        .get(person)
        .is_some_and(|machines| machines.iter().any(|name| name == machine));
    if !already {
        anyhow::ensure!(
            total < MAX_PERSON_MACHINES,
            "proxy_target: a person has at most {MAX_PERSON_MACHINES} machines"
        );
        known
            .requested
            .entry(person.to_owned())
            .or_default()
            .push(machine.to_owned());
    }
    Ok(merged(&known) != before)
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// How long ago `then` was at `now`, both in milliseconds: "5m ago".
pub fn ago(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then) / 1000;
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn person_machine_reports_say_when_they_change() {
        assert!(set_instance_machines(
            "test-ana",
            vec!["b".into(), "a".into()]
        ));
        assert!(!set_instance_machines(
            "test-ana",
            vec!["a".into(), "b".into()]
        ));
        assert!(set_instance_machines("test-ana", vec!["a".into()]));
    }

    #[test]
    fn a_person_gets_a_bounded_number_of_machines() {
        let listed: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
        set_instance_machines("test-many", listed);
        for i in 0..6 {
            request_instance_machine("test-many", &format!("r{i}")).unwrap();
        }
        // Listed and requested count together.
        let refused = request_instance_machine("test-many", "r6").unwrap_err();
        assert!(refused.to_string().contains("at most 16"), "{refused}");
        // One they already have is no new machine.
        assert!(request_instance_machine("test-many", "l3").is_ok());
        assert!(request_instance_machine("test-many", "r2").is_ok());
    }
}
