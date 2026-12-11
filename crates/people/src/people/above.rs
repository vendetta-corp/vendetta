//! What people asks of the areas above it (projects, workflows), beyond what
//! agents asks ([`vendetta_agents::agents::above`]); `vendetta-projects` registers it
//! at startup.

use anyhow::Result;
use serde_json::Value;
use std::sync::OnceLock;
use vendetta_protocol::rpc::projects::ProjectRecord;

pub trait Above: Send + Sync {
    /// Merges what sandbox `place` reported of its projects.
    fn merge_place(
        &self,
        place: &str,
        reported: &[ProjectRecord],
        repo: Option<&str>,
    ) -> Result<()>;
    /// A sandbox's ask of the host's workflows, answered; `None` when `payload` is not one.
    fn serve_workflows(
        &self,
        link: &crate::people::sandboxes::link::Link,
        payload: &Value,
    ) -> Option<Result<Value>>;
    /// Placement rules' word on a start of `provider` on place `place` (a
    /// sandbox of this worker's), naming `login` or none: refused
    /// `harness_denied`/`login_denied` before anything starts.
    fn check_start(
        &self,
        place: &str,
        provider: &str,
        login: Option<vendetta_protocol::rpc::launch::LoginPick>,
    ) -> Result<()>;
}

static ABOVE: OnceLock<&'static dyn Above> = OnceLock::new();

/// Registers the areas above: once, before people asks them anything. A
/// second registration panics.
pub fn install(above: &'static dyn Above) {
    assert!(
        ABOVE.set(above).is_ok(),
        "the areas above people are installed once"
    );
}

/// The areas above people.
pub fn above() -> &'static dyn Above {
    *ABOVE
        .get()
        .expect("the areas above people are installed at startup")
}
