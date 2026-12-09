//! What people asks of the areas above it (projects, workflows), beyond what
//! agents asks ([`crate::agents::above`]); the binary registers it at startup.

use anyhow::Result;
use serde_json::Value;
use std::sync::OnceLock;
use vendetta_protocol::rpc::projects::ProjectRecord;

/// An owner's resume of a declared agent, claimed until it settles.
pub(crate) type ResumeClaim = (String, String, i64);

pub(crate) trait Above: Send + Sync {
    /// Whether a project file declares the agent `conversation` or `process` names.
    fn is_declared(&self, conversation: &str, process: &str) -> bool;
    /// Forgets deleted conversations `keys` in the declarations.
    fn forget_declared(&self, keys: &[String]) -> Result<()>;
    /// Claims the owner's resume of the declared agent `keys` name, if any.
    fn claim_owner_resume(&self, keys: &[&str]) -> Result<Option<ResumeClaim>>;
    /// Settles `claim`: done, or `failed` and why.
    fn settle_owner_resume(&self, claim: &ResumeClaim, failed: Option<String>) -> Result<()>;
    /// Marks listed `entries` the project files declare.
    fn mark_declared(&self, entries: &mut [Value]);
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
}

static ABOVE: OnceLock<&'static dyn Above> = OnceLock::new();

/// Registers the areas above: once, before people asks them anything.
pub(crate) fn install(above: &'static dyn Above) {
    let _ = ABOVE.set(above);
}

/// The areas above people.
pub(crate) fn above() -> &'static dyn Above {
    *ABOVE
        .get()
        .expect("the areas above people are installed at startup")
}
