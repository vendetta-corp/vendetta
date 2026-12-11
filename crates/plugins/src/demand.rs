//! Plugins that run only while something asks for them
//! ([`crate::Manifest::on_demand`]): each ask starts one that is not running,
//! and it stops once nothing asked for it for [`IDLE`].

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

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
    /// The enabled plugins that run on demand, as the supervisor last set.
    static ENABLED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

/// The supervisor's: `names` are the enabled plugins that run on demand.
pub(crate) fn enabled(names: impl IntoIterator<Item = String>) {
    *ENABLED.lock().unwrap() = names.into_iter().collect();
}

/// Whether plugin `name` is enabled and runs on demand.
pub fn on_demand(name: &str) -> bool {
    ENABLED.lock().unwrap().contains(name)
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
    ASKED
        .lock()
        .unwrap()
        .insert(name.to_owned(), Instant::now());
}

/// Whether plugin `name` was asked for within [`IDLE`].
pub(crate) fn wanted(name: &str) -> bool {
    ASKED
        .lock()
        .unwrap()
        .get(name)
        .is_some_and(|asked| asked.elapsed() < idle())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_manager_runs_on_demand_only_while_its_plugin_is_enabled() {
        enabled([]);
        assert_eq!(secrets_plugin("pass"), None);
        enabled(["proton-pass".to_owned()]);
        assert_eq!(secrets_plugin("pass"), Some("proton-pass"));
        assert_eq!(secrets_plugins(), [("pass", "proton-pass")]);
        assert_eq!(secrets_plugin("bw"), None);
        assert!(!wanted("proton-pass"));
        demand("proton-pass");
        assert!(wanted("proton-pass"));
    }
}
