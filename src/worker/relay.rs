//! The coordinator's plugins on this worker (docs/dev/coordinator-apps.md,
//! "Relay"): the coordinator's `app`, `ntfy`, and `webhooks` reach a worker through a
//! channel of the link whose hello names `relay:NAME`. The worker serves the
//! plugin's connection on that channel in its own process, as the supervised
//! plugin `coordinator-NAME` with the shipped plugin's manifest: its calls
//! carry the plugin's rights, never the owner's, and it sees the fleet as the
//! worker's own plugins do (`control::server`).

/// The plugins a coordinator relays to a worker.
pub(crate) fn relayed(plugin: &str) -> Option<vendetta_plugins::Manifest> {
    vendetta_plugins::shipped_manifest(plugin)
        .filter(|manifest| manifest.serves_apps || manifest.delivers_alerts || plugin == "webhooks")
}

/// What a relayed plugin is named on this worker, apart from its own of that name.
pub(crate) fn name(plugin: &str) -> String {
    format!("coordinator-{plugin}")
}
