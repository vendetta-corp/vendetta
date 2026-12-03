//! A VM's disks: its OS disk, a qcow2 overlay on its base capped at `size`,
//! and a host's home disk; and the folder's labels.

use crate::{NOT_BUILT, budget::Budget, image::Base, layout::Layout};
use anyhow::{Result, bail};
use std::{collections::BTreeMap, path::PathBuf};

/// Makes `name`'s OS disk on `base`, replacing one there (a recreate).
pub fn os_disk(
    _layout: &Layout,
    _budget: &Budget,
    _name: &str,
    _base: &Base,
    _size: u64,
) -> Result<PathBuf> {
    bail!(NOT_BUILT)
}

/// Makes a host's home disk: sparse ext4 of `size`, owned by `owner` at its root.
pub fn home_disk(
    _layout: &Layout,
    _budget: &Budget,
    _name: &str,
    _owner: (u32, u32),
    _size: u64,
) -> Result<PathBuf> {
    bail!(NOT_BUILT)
}

pub fn write_labels(_layout: &Layout, _name: &str, _labels: &[(String, String)]) -> Result<()> {
    bail!(NOT_BUILT)
}

pub fn labels(_layout: &Layout, _name: &str) -> Result<BTreeMap<String, String>> {
    bail!(NOT_BUILT)
}

/// The image id `name`'s OS disk was made from.
pub fn image_of(_layout: &Layout, _name: &str) -> Result<Option<String>> {
    bail!(NOT_BUILT)
}

/// Allocated bytes of `name`'s disks.
pub fn allocated(_layout: &Layout, _name: &str) -> Result<u64> {
    bail!(NOT_BUILT)
}

/// Removes `name`'s folder and everything in it.
pub fn remove(_layout: &Layout, _name: &str) -> Result<()> {
    bail!(NOT_BUILT)
}
