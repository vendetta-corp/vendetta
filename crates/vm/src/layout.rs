//! The VM folder: `bases/ID/`, `disks/NAME/`, `disks/.making/NAME/`,
//! `volumes/VOLUME.{img,json}`, and `vms.lock`, which everything that allocates holds.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub root: PathBuf,
    /// The folder of the VMs' folders.
    vms: &'static str,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            vms: "disks",
        }
    }

    /// The same folder, its VMs those being made (`crate::making`): in `disks/`, which may
    /// be a file system of its own, and no VM's name.
    pub fn making(&self) -> Self {
        Self {
            root: self.root.clone(),
            vms: "disks/.making",
        }
    }

    pub fn vms(&self) -> PathBuf {
        self.root.join(self.vms)
    }

    /// A base's folder: `rootfs.raw`, `vmlinuz`, `initrd.img`, `meta.json`.
    pub fn base(&self, image_id: &str) -> PathBuf {
        self.root.join("bases").join(short(image_id))
    }

    /// A VM's folder: `os.qcow2`, `seed.img`, `labels.json`, and a host's
    /// `home.img`.
    pub fn disks(&self, name: &str) -> PathBuf {
        self.vms().join(name)
    }

    pub fn volume(&self, volume: &str) -> PathBuf {
        self.root.join("volumes").join(format!("{volume}.img"))
    }

    pub fn volume_labels(&self, volume: &str) -> PathBuf {
        self.root.join("volumes").join(format!("{volume}.json"))
    }

    pub fn lock(&self) -> PathBuf {
        self.root.join("vms.lock")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// An image id without its `sha256:`, as a folder name.
fn short(image_id: &str) -> &str {
    image_id.strip_prefix("sha256:").unwrap_or(image_id)
}
