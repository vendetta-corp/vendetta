//! The worker, as `vendetta update` asks it ([`crate::update::above`]).

use anyhow::Result;
use std::path::{Path, PathBuf};

struct Areas;

impl crate::update::above::Above for Areas {
    fn upload(&self, config: Option<PathBuf>, folder: &Path) -> Result<String> {
        super::coordinator::upload(config, folder)
    }

    fn fetch(&self, config: Option<PathBuf>, revision: &str, into: &Path) -> Result<()> {
        super::coordinator::fetch(config, revision, into)
    }

    fn report(
        &self,
        config: Option<PathBuf>,
        revision: &str,
        state: &str,
        error: Option<String>,
    ) -> Result<()> {
        super::coordinator::report(config, revision, state, error)
    }

    fn running(&self) -> Result<Option<crate::update::above::RunningWorker>> {
        super::notifications::running()
    }

    fn stop_running(&self) -> Result<()> {
        super::notifications::stop_running()
    }
}

/// Lets agents, people, and updates ask the areas above them: once, at
/// startup, or in a test, which may call it again.
pub(crate) fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        vendetta_projects::above::install();
        crate::update::above::install(&Areas);
    });
}
