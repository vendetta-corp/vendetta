//! The image pipeline: a container image (the `guest` or `host` target) to a
//! VM's base, once per image id. A never-started container of it is exported
//! and `mke2fs -d` makes a sparse raw ext4 of the tar, with no root and every
//! owner kept; its kernel and initrd are copied out of `/boot`.

use crate::{NOT_BUILT, budget::Budget, layout::Layout};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What a base was made from: the image's id and labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseMeta {
    pub image_id: String,
    /// The image's sources hash label (`integrations/sandbox/sources.sh`).
    pub sources: String,
    pub commit: String,
    /// The kernel's version, `6.12.118+deb13-cloud-amd64`.
    pub kernel: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub dir: PathBuf,
    /// Raw ext4, the backing file of every OS disk made from it.
    pub rootfs: PathBuf,
    /// The bzImage both VMMs boot.
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    pub meta: BaseMeta,
}

/// The container runtime that holds the images (`[vms] images`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Images {
    pub program: PathBuf,
}

/// `image_id`'s base, made when missing (within the budget).
pub fn base_for(
    _layout: &Layout,
    _budget: &Budget,
    _images: &Images,
    _image_id: &str,
) -> Result<Base> {
    bail!(NOT_BUILT)
}

/// The base of `image_id` when made.
pub fn base(_layout: &Layout, _image_id: &str) -> Result<Option<Base>> {
    bail!(NOT_BUILT)
}

/// Removes every base no disk backs; the bytes freed.
pub fn prune(_layout: &Layout) -> Result<u64> {
    bail!(NOT_BUILT)
}
