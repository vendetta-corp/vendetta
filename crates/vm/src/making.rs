//! A VM while it is made, aside in `disks/.making/NAME`, and renamed to `disks/NAME` once
//! whole: each there has its record and every disk. What a killed make or removal left
//! aside never booted, or was to go, and the next one deletes it.

use crate::{
    budget,
    disk::{check_name, names},
    image::private_dir,
    layout::Layout,
    util::allocated,
};
use anyhow::{Context, Result, ensure};
use std::{fs::File, path::PathBuf};

/// One VM being made; dropped before [`Making::finish`], nothing of it stays.
#[derive(Debug)]
pub struct Making {
    aside: Layout,
    dir: PathBuf,
    to: PathBuf,
    /// The folder, locked for as long as this process makes it.
    _held: File,
}

impl Making {
    /// Refuses a name that is taken, by either provisioner's VM.
    pub fn begin(layout: &Layout, name: &str) -> Result<Self> {
        check_name(name)?;
        let _lock = budget::lock(layout)?;
        sweep(layout)?;
        let to = layout.disks(name);
        ensure!(!to.exists(), "{name} already exists: {}", to.display());
        let aside = layout.making();
        let dir = aside.disks(name);
        ensure!(
            !dir.exists(),
            "{name} is being made, or what is left of it cannot be removed: {}",
            dir.display()
        );
        private_dir(&dir)?;
        let held = File::open(&dir)?;
        held.try_lock()
            .with_context(|| format!("Locking {}", dir.display()))?;
        Ok(Self {
            aside,
            dir,
            to,
            _held: held,
        })
    }

    /// The VM folder with this VM where it is made: for its disks, labels, and record.
    pub fn layout(&self) -> &Layout {
        &self.aside
    }

    /// It is whole: puts it in its place, under the lock, as a prune looks in both.
    pub fn finish(self) -> Result<()> {
        let _lock = budget::lock(&self.aside)?;
        private_dir(self.to.parent().context("A VM's folder")?)?;
        let done = std::fs::rename(&self.dir, &self.to)
            .with_context(|| format!("Putting {} in place", self.to.display()));
        // Under the lock still: past it, another may be making one of this name there.
        drop(self);
        done
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Deletes what is aside and nobody makes; the bytes freed. One that cannot be deleted
/// stands in the way of its own name only. The VM folder's lock is held.
pub(crate) fn sweep(layout: &Layout) -> Result<u64> {
    let aside = layout.making();
    let mut freed = 0;
    for name in names(&aside)? {
        let dir = aside.disks(&name);
        // One that failed removes its own.
        let left = File::open(&dir).is_ok_and(|dir| dir.try_lock().is_ok());
        if !left {
            continue;
        }
        let bytes = allocated(&dir).unwrap_or(0);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => freed += bytes,
            Err(error) => eprintln!("Removing {}, left over: {error}", dir.display()),
        }
    }
    Ok(freed)
}
