//! Volumes as sparse raw ext4 files (`mke2fs -E root_owner=`), their labels
//! beside them. A VM sees each as a virtio disk whose serial is
//! [`serial`] of its name; the seed says where it mounts.

use crate::{NOT_BUILT, budget::Budget, layout::Layout};
use anyhow::{Result, bail};
use std::collections::BTreeMap;

/// A volume file's most, thin.
pub const DEFAULT_SIZE: u64 = 20 << 30;

/// The disk serial of volume `name`: `vol-` and 8 hex digits of its name's
/// FNV-1a hash (virtio serials hold 20 bytes).
pub fn serial(name: &str) -> String {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("vol-{hash:08x}")
}

pub fn create(
    _layout: &Layout,
    _budget: &Budget,
    _name: &str,
    _labels: &[(String, String)],
    _owner: (u32, u32),
    _size: u64,
) -> Result<()> {
    bail!(NOT_BUILT)
}

/// Its labels, `None` when there is no such volume.
pub fn labels(_layout: &Layout, _name: &str) -> Result<Option<BTreeMap<String, String>>> {
    bail!(NOT_BUILT)
}

pub fn remove(_layout: &Layout, _name: &str) -> Result<()> {
    bail!(NOT_BUILT)
}

#[cfg(test)]
mod tests {
    #[test]
    fn serials_fit_virtio_and_differ_by_name() {
        let a = super::serial("vendetta-groceries-claude");
        assert_eq!(a.len(), 12);
        assert!(a.starts_with("vol-"));
        assert_ne!(a, super::serial("vendetta-groceries-state"));
        assert_eq!(a, super::serial("vendetta-groceries-claude"));
    }
}
