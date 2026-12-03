//! The VM folder's disk budget: allocated bytes in the folder under
//! `[vms] budget`, and its filesystem above `[vms] min_free`. Every call that
//! allocates checks it under the folder's lock and refuses with
//! [`ERROR`] when either would break.

use crate::{NOT_BUILT, layout::Layout};
use anyhow::{Result, bail};

/// A refusal's first word.
pub const ERROR: &str = "vm_disk_budget";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    pub total: u64,
    pub min_free: u64,
}

/// The folder now: allocated bytes (`st_blocks`) and its filesystem's free.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub fs_free: u64,
}

/// The folder's lock, held while something allocates.
pub struct Lock {
    _file: std::fs::File,
}

impl Budget {
    pub fn from_settings(settings: &crate::settings::VmSettings) -> Result<Self> {
        Ok(Self {
            total: crate::settings::bytes(&settings.budget)?,
            min_free: crate::settings::bytes(&settings.min_free)?,
        })
    }

    /// Takes the folder's lock.
    pub fn lock(&self, _layout: &Layout) -> Result<Lock> {
        bail!(NOT_BUILT)
    }

    pub fn usage(&self, _layout: &Layout) -> Result<Usage> {
        bail!(NOT_BUILT)
    }

    /// Whether `needs` more bytes fit; the refusal names the figures and
    /// `vendetta vm prune`.
    pub fn check(&self, _lock: &Lock, _layout: &Layout, _needs: u64) -> Result<()> {
        bail!(NOT_BUILT)
    }

    /// For `describe`: used, total, and what is left for new disks.
    pub fn report(&self, _layout: &Layout) -> Result<vendetta_provision::host::Budget> {
        bail!(NOT_BUILT)
    }
}
