//! What the worker starts agents with (`launch_options`): read when a session menu or a
//! message to the Master first needs it. A worker that can't say so keeps no chat away.

use super::*;

#[derive(Clone, Default)]
pub(super) struct Launch {
    /// Whether the worker can start the Master.
    pub(super) master_start: bool,
    /// The harness new sessions start with, when the worker names one.
    pub(super) default_provider: Option<ProviderId>,
    /// What the session wizard offers.
    pub(super) providers: Vec<ProviderId>,
}

impl Launch {
    fn read(options: &Value) -> Self {
        let id = |value: &Value| ProviderId::new(value.as_str()?).ok();
        Self {
            master_start: options["master_start"] == true,
            default_provider: id(&options["default_provider"]),
            providers: options["providers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| id(&entry["provider"]))
                .collect(),
        }
    }
}

impl Router {
    /// Asked until the worker answers once.
    pub(super) fn launch(&mut self) -> Result<&Launch> {
        if self.launch.is_none() {
            let options = self.call("launch_options", json!({}))?;
            self.launch = Some(Launch::read(&options));
        }
        self.launch.as_ref().context("No launch options")
    }

    /// Whether the worker is known to start the Master.
    pub(super) fn starts_master(&mut self) -> bool {
        self.launch().is_ok_and(|launch| launch.master_start)
    }
}

#[cfg(any(test, feature = "testing"))]
impl Router {
    pub(crate) fn configure_master_start(&mut self, startable: bool) {
        self.launch.get_or_insert_default().master_start = startable;
    }

    pub(crate) fn configure_default_provider(&mut self, provider: Option<ProviderId>) {
        self.launch.get_or_insert_default().default_provider = provider;
    }

    pub(crate) fn configure_launch_providers(&mut self, providers: Vec<ProviderId>) {
        self.launch.get_or_insert_default().providers = providers;
    }
}
