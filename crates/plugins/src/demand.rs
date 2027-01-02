//! Plugins that run only while something asks for them
//! ([`crate::Manifest::on_demand`]): each ask starts one that is not running,
//! and it stops once nothing asked for it for [`IDLE`].

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

use crate::supervisor::Bell;

/// How long an on-demand plugin keeps running with nothing asking for it.
const IDLE: Duration = Duration::from_secs(10 * 60);

/// The password managers whose plugin runs on demand, by the scheme of the
/// `secrets-SCHEME` service it serves.
const SECRETS: [(&str, &str); 1] = [("pass", "proton-pass")];

vendetta_instance::instance_local! {
    /// When each plugin was last asked for.
    static ASKED: Mutex<HashMap<String, Instant>> = Mutex::new(HashMap::new());
}
vendetta_instance::instance_local! {
    /// Those wanted until released, however long that takes, and since when.
    static HELD: Mutex<HashMap<String, Instant>> = Mutex::new(HashMap::new());
}
vendetta_instance::instance_local! {
    /// What each supervisor in this process last set. The coordinator runs two.
    static SETS: Mutex<HashMap<u64, Set>> = Mutex::new(HashMap::new());
}

vendetta_instance::instance_local! {
    /// The supervising threads of plugins, by plugin: what is asked of one rings it.
    static BELLS: Mutex<Vec<(String, Weak<Bell>)>> = Mutex::new(Vec::new());
}

/// Rings `bell` whenever plugin `name` is asked for or held.
pub(crate) fn rings(name: &str, bell: &Arc<Bell>) {
    let mut bells = BELLS.lock().unwrap();
    bells.retain(|(_, bell)| bell.strong_count() > 0);
    bells.push((name.to_owned(), Arc::downgrade(bell)));
}

/// The supervising threads of plugins `names` look again now whether they may run.
pub fn ring(names: &BTreeSet<String>) {
    let bells = BELLS.lock().unwrap();
    for (_, bell) in bells.iter().filter(|(name, _)| names.contains(name)) {
        if let Some(bell) = bell.upgrade() {
            bell.ring();
        }
    }
}

/// A supervisor's plugins.
#[derive(Default)]
pub(crate) struct Set {
    /// Every enabled one.
    pub all: BTreeSet<String>,
    /// Those that run on demand.
    pub on_demand: BTreeSet<String>,
    /// Vendetta's own, run by the program it ships.
    pub shipped: BTreeSet<String>,
}

/// The supervisor `id`'s plugins now.
pub(crate) fn set(id: u64, plugins: Set) {
    SETS.lock().unwrap().insert(id, plugins);
}

/// The supervisor `id` ended.
pub(crate) fn forget(id: u64) {
    SETS.lock().unwrap().remove(&id);
}

/// Whether plugin `name` is enabled, running or still starting, by any supervisor.
pub fn is_enabled(name: &str) -> bool {
    SETS.lock()
        .unwrap()
        .values()
        .any(|set| set.all.contains(name))
}

/// Whether plugin `name` is enabled and Vendetta's own program, not one a table's
/// `command` puts in its place.
pub fn as_shipped(name: &str) -> bool {
    let sets = SETS.lock().unwrap();
    let mut enabled = sets
        .values()
        .filter(|set| set.all.contains(name))
        .peekable();
    enabled.peek().is_some() && enabled.all(|set| set.shipped.contains(name))
}

/// Whether plugin `name` is enabled and runs on demand.
pub fn on_demand(name: &str) -> bool {
    SETS.lock()
        .unwrap()
        .values()
        .any(|set| set.on_demand.contains(name))
}

/// The schemes whose `secrets-SCHEME` an enabled on-demand plugin serves,
/// with that plugin, running or not.
pub fn secrets_plugins() -> Vec<(&'static str, &'static str)> {
    SECRETS
        .into_iter()
        .filter(|(_, plugin)| on_demand(plugin))
        .collect()
}

/// The enabled on-demand plugin that serves `secrets-SCHEME`, if any.
pub fn secrets_plugin(scheme: &str) -> Option<&'static str> {
    secrets_plugins()
        .into_iter()
        .find(|(served, _)| *served == scheme)
        .map(|(_, plugin)| plugin)
}

/// [`IDLE`], shortened for an owned test worker by `VENDETTA_TEST_PLUGIN_IDLE_MS`.
pub(crate) fn idle() -> Duration {
    vendetta_instance::instance_local! {
        static SET: OnceLock<Duration> = OnceLock::new();
    }
    *SET.get_or_init(|| vendetta_protocol::deadline("PLUGIN_IDLE", IDLE))
}

/// Plugin `name` is wanted now: an on-demand plugin starts if it is not
/// running, and runs at least [`IDLE`] more. Any other ignores it.
pub fn demand(name: &str) {
    let expired = {
        let mut asked = ASKED.lock().unwrap();
        let now = Instant::now();
        asked
            .insert(name.to_owned(), now)
            .is_none_or(|last| now.duration_since(last) >= idle())
    };
    // Asked for within that time, it runs or its thread was rung.
    if expired {
        ring(&BTreeSet::from([name.to_owned()]));
    }
}

/// The harness plugins `names`, and no other, are wanted until [`release`]d by
/// declaring themselves: each starts, and starts again whenever it exits.
pub fn hold(names: BTreeSet<String>) {
    let mut held = HELD.lock().unwrap();
    held.retain(|name, _| names.contains(name));
    let new: BTreeSet<String> = names
        .into_iter()
        .filter(|name| !held.contains_key(name))
        .collect();
    held.extend(new.iter().map(|name| (name.clone(), Instant::now())));
    drop(held);
    ring(&new);
}

/// Since when plugin `name` is held.
pub(crate) fn held(name: &str) -> Option<Instant> {
    HELD.lock().unwrap().get(name).copied()
}

/// Plugin `name` is held no more: it runs [`IDLE`] from now, as after any ask.
pub fn release(name: &str) {
    demand(name);
    HELD.lock().unwrap().remove(name);
}

/// Whether plugin `name` is held, or was asked for within [`IDLE`].
pub(crate) fn wanted(name: &str) -> bool {
    if held(name).is_some() {
        return true;
    }
    ASKED
        .lock()
        .unwrap()
        .get(name)
        .is_some_and(|asked| asked.elapsed() < idle())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(of: &[&str]) -> BTreeSet<String> {
        of.iter().map(|name| (*name).to_owned()).collect()
    }

    fn set(id: u64, all: BTreeSet<String>, on_demand: BTreeSet<String>) {
        super::set(
            id,
            Set {
                all,
                on_demand,
                ..Set::default()
            },
        );
    }

    #[test]
    fn a_plugin_is_as_shipped_only_where_every_supervisor_runs_vendettas_own() {
        let plugins = |shipped: &[&str]| Set {
            all: names(&["shipped-a"]),
            shipped: names(shipped),
            ..Set::default()
        };
        assert!(!as_shipped("shipped-a"));
        super::set(903, plugins(&["shipped-a"]));
        assert!(as_shipped("shipped-a"));
        super::set(904, plugins(&[]));
        assert!(!as_shipped("shipped-a"));
        forget(903);
        forget(904);
    }

    #[test]
    fn a_password_manager_runs_on_demand_only_while_its_plugin_is_enabled() {
        set(900, names(&[]), names(&[]));
        assert_eq!(secrets_plugin("pass"), None);
        set(900, names(&["proton-pass"]), names(&["proton-pass"]));
        assert_eq!(secrets_plugin("pass"), Some("proton-pass"));
        assert_eq!(secrets_plugins(), [("pass", "proton-pass")]);
        assert_eq!(secrets_plugin("bw"), None);
        assert!(!wanted("proton-pass"));
        demand("proton-pass");
        assert!(wanted("proton-pass"));
        forget(900);
    }

    #[test]
    fn a_second_supervisor_does_not_drop_what_the_first_enabled() {
        set(
            901,
            names(&["first-a", "first-b"]),
            names(&["first-demand"]),
        );
        set(902, names(&["second-a"]), names(&[]));
        assert!(is_enabled("first-a") && is_enabled("second-a"));
        assert!(on_demand("first-demand"));
        forget(901);
        assert!(!is_enabled("first-a") && !on_demand("first-demand"));
        assert!(is_enabled("second-a"));
        forget(902);
    }
}
