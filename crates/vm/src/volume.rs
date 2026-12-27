//! Volumes as sparse raw ext4 files (`mke2fs -E root_owner=`), their labels
//! beside them. A VM sees each as a virtio disk whose serial is
//! [`serial`] of its name; the seed says where it mounts.

use crate::{
    budget::Budget,
    image::{aside, make_ext4, private_dir},
    layout::Layout,
    util::write_file,
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// A volume file's most, thin.
pub const DEFAULT_SIZE: u64 = 20 << 30;

/// The disk serial of volume `name`: `vol-` and 8 hex digits of its name's
/// FNV-1a hash (virtio serials hold 20 bytes).
pub fn serial(name: &str) -> String {
    format!("vol-{:08x}", hash(name))
}

/// FNV-1a.
pub(crate) fn hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// Makes volume `name`: sparse ext4 of `size`, its root owned by `owner`.
/// One already there is kept, with its labels, as `volume create` does.
pub fn create(
    layout: &Layout,
    budget: &Budget,
    name: &str,
    labels: &[(String, String)],
    owner: (u32, u32),
    size: u64,
) -> Result<()> {
    crate::disk::check_name(name)?;
    let lock = budget.lock(layout)?;
    let path = layout.volume(name);
    if path.try_exists()? {
        return Ok(());
    }
    budget.check(&lock, layout, 1 << 20)?;
    private_dir(path.parent().context("A volume's folder")?)?;
    let labels: BTreeMap<&str, &str> = labels
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    write_file(
        &layout.volume_labels(name),
        &serde_json::to_vec_pretty(&labels)?,
        0o600,
    )?;
    let made = make_ext4(&path, size, owner, None, &serial(name));
    if made.is_err() {
        let _ = std::fs::remove_file(layout.volume_labels(name));
    }
    made
}

/// Its labels, `None` when there is no such volume.
pub fn labels(layout: &Layout, name: &str) -> Result<Option<BTreeMap<String, String>>> {
    crate::disk::check_name(name)?;
    let path = layout.volume(name);
    if !path
        .try_exists()
        .with_context(|| format!("Looking for {}", path.display()))?
    {
        return Ok(None);
    }
    match std::fs::read(layout.volume_labels(name)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Some(BTreeMap::new())),
        Err(error) => Err(error.into()),
    }
}

pub fn remove(layout: &Layout, name: &str) -> Result<()> {
    crate::disk::check_name(name)?;
    let _lock = crate::budget::lock(layout)?;
    let volume = layout.volume(name);
    // A maker that was killed left the second.
    let half = aside(&volume);
    for path in [volume, half, layout.volume_labels(name)] {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error).with_context(|| format!("Removing {}", path.display()));
            }
            _ => {}
        }
    }
    Ok(())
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
