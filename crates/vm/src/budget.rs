//! The VM folder's disk budget: allocated bytes in the folder under
//! `[vms] budget`, and its filesystem above `[vms] min_free`. Every call that
//! allocates checks it under the folder's lock and refuses with
//! [`ERROR`] when either would break.

use crate::{
    layout::Layout,
    util::{allocated, human},
};
use anyhow::{Context, Result, bail};
use std::{
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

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
    pub fn from_settings(settings: &vendetta_provision::vm_settings::VmSettings) -> Result<Self> {
        Ok(Self {
            total: vendetta_provision::vm_settings::bytes(&settings.budget)?,
            min_free: vendetta_provision::vm_settings::bytes(&settings.min_free)?,
        })
    }

    /// Takes the folder's lock, making the folder when missing (0700).
    pub fn lock(&self, layout: &Layout) -> Result<Lock> {
        lock(layout)
    }

    pub fn usage(&self, layout: &Layout) -> Result<Usage> {
        Ok(Usage {
            used: allocated(layout.root())?,
            fs_free: fs_free(&existing(layout.root()))?,
        })
    }

    /// Whether `needs` more bytes fit; the refusal names the figures and
    /// `vendetta vm prune`.
    pub fn check(&self, lock: &Lock, layout: &Layout, needs: u64) -> Result<()> {
        self.check_once_freed(lock, layout, needs, 0)
    }

    /// [`Budget::check`] as it will be with `freed` bytes of the folder gone.
    pub fn check_once_freed(
        &self,
        _lock: &Lock,
        layout: &Layout,
        needs: u64,
        freed: u64,
    ) -> Result<()> {
        let now = self.usage(layout)?;
        let usage = Usage {
            used: now.used.saturating_sub(freed),
            fs_free: now.fs_free.saturating_add(freed),
        };
        let over_budget = usage.used.saturating_add(needs) > self.total;
        let under_floor = usage.fs_free < self.min_free.saturating_add(needs);
        if over_budget || under_floor {
            let more = if needs > 0 {
                format!(" for {} more", human(needs))
            } else {
                String::new()
            };
            bail!(
                "{ERROR}: {} of {} used, {} free on {} (needs {}){more}: \
                 run vendetta vm prune or raise [vms] budget",
                human(usage.used),
                human(self.total),
                human(usage.fs_free),
                mount_point(&existing(layout.root())).display(),
                human(self.min_free),
            );
        }
        Ok(())
    }

    /// For `describe`: used, total, and what is left for new disks.
    pub fn report(&self, layout: &Layout) -> Result<vendetta_provision::host::Budget> {
        let usage = self.usage(layout)?;
        Ok(vendetta_provision::host::Budget {
            used: usage.used,
            total: self.total,
            free: self
                .total
                .saturating_sub(usage.used)
                .min(usage.fs_free.saturating_sub(self.min_free)),
        })
    }
}

/// The folder's lock, for what changes it without allocating (a removal).
pub(crate) fn lock(layout: &Layout) -> Result<Lock> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(layout.root())
        .with_context(|| format!("Making {}", layout.root().display()))?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(layout.lock())
        .with_context(|| format!("Opening {}", layout.lock().display()))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error()).context("Locking the VM folder");
    }
    Ok(Lock { _file: file })
}

/// `path` or its nearest existing parent.
fn existing(path: &Path) -> PathBuf {
    let mut path = path.to_path_buf();
    while !path.exists() {
        if !path.pop() {
            return PathBuf::from("/");
        }
    }
    path
}

fn fs_free(path: &Path) -> Result<u64> {
    let text = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(text.as_ptr(), &mut stat) } != 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("statvfs {}", path.display()));
    }
    Ok(stat.f_bavail as u64 * stat.f_frsize as u64)
}

/// Where `path`'s filesystem is mounted: its highest parent on the same device.
fn mount_point(path: &Path) -> PathBuf {
    let device = |path: &Path| std::fs::metadata(path).map(|m| m.dev()).ok();
    let Some(own) = device(path) else {
        return path.to_path_buf();
    };
    let mut point = path.to_path_buf();
    while let Some(parent) = point.parent() {
        if device(parent) != Some(own) {
            break;
        }
        point = parent.to_path_buf();
    }
    point
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_budget_refuses_naming_the_figures() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path().join("vms"));
        let budget = Budget {
            total: 1 << 20,
            min_free: 0,
        };
        let lock = budget.lock(&layout).unwrap();
        std::fs::write(layout.root().join("filler"), vec![1u8; 2 << 20]).unwrap();
        let error = budget.check(&lock, &layout, 0).unwrap_err().to_string();
        assert!(
            error.starts_with("vm_disk_budget: 2 MiB of 1 MiB used, "),
            "{error}"
        );
        assert!(error.contains(" free on /"), "{error}");
        assert!(error.contains("(needs 0 MiB)"), "{error}");
        assert!(error.ends_with("run vendetta vm prune or raise [vms] budget"));
        let error = budget
            .check(&lock, &layout, 5 << 20)
            .unwrap_err()
            .to_string();
        assert!(error.contains("for 5 MiB more"), "{error}");
        let roomy = Budget {
            total: 1 << 30,
            min_free: 0,
        };
        roomy.check(&lock, &layout, 1 << 20).unwrap();
        // The filesystem's floor refuses too, however roomy the budget.
        let floor = Budget {
            total: u64::MAX / 2,
            min_free: u64::MAX / 4,
        };
        let error = floor.check(&lock, &layout, 0).unwrap_err().to_string();
        assert!(
            error.starts_with(ERROR) && error.contains("free on /"),
            "{error}"
        );
        let report = roomy.report(&layout).unwrap();
        assert!(report.used >= 2 << 20 && report.total == 1 << 30);
        assert!(report.free <= report.total - report.used);
    }
}
