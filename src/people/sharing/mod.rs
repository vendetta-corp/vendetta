//! What the admin gives people and projects (docs/dev/plans/sharing.md): the
//! sharing store, its resolver, and the overview the apps draw People from.

pub(crate) mod overview;

use crate::control::methods::Control;
use anyhow::Result;
use serde_json::Value;

const METHODS: &[&str] = &[
    "people_overview",
    "sharing_set",
    "sharing_sources",
    "sharing_search",
];

/// Routes one call, or `None` for the rest of the worker.
pub(crate) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    anyhow::ensure!(
        std::env::var_os(crate::people::machines::INSIDE_ENV).is_none(),
        "machine_unsupported: {name} is the host's, never a machine's"
    );
    overview::route(control, name, args).map(Some)
}
