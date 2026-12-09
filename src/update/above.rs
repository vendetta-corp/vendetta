//! What `vendetta update` asks of the worker: the coordinator's releases and
//! the running worker; the binary registers it at startup ([`install`]).

use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The running worker as `vendetta update` restarts it.
pub(crate) struct RunningWorker {
    pub(crate) pid: u32,
    pub(crate) ready: bool,
    /// Each plugin's state.
    pub(crate) plugins: BTreeMap<String, String>,
}

pub(crate) trait Above: Send + Sync {
    /// Uploads the release in `folder` to the coordinator: its name there.
    fn upload(&self, config: Option<PathBuf>, folder: &Path) -> Result<String>;
    /// Fetches `revision` for this platform into `into`.
    fn fetch(&self, config: Option<PathBuf>, revision: &str, into: &Path) -> Result<()>;
    /// Tells the coordinator what this worker's apply or rollback of `revision` did.
    fn report(
        &self,
        config: Option<PathBuf>,
        revision: &str,
        state: &str,
        error: Option<String>,
    ) -> Result<()>;
    /// The running worker; `None` while it is stopped.
    fn running(&self) -> Result<Option<RunningWorker>>;
    /// Stops the running worker.
    fn stop_running(&self) -> Result<()>;
}

static ABOVE: OnceLock<&'static dyn Above> = OnceLock::new();

/// Registers the worker: once, before an update asks it anything.
pub(crate) fn install(above: &'static dyn Above) {
    let _ = ABOVE.set(above);
}

/// The worker, as an update asks it.
pub(crate) fn above() -> &'static dyn Above {
    *ABOVE.get().expect("the worker is installed at startup")
}
