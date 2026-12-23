//! Volumes as sparse raw ext4 files (`mke2fs -E root_owner=`), their labels
//! beside them. A VM sees each as a virtio disk whose serial is
//! [`serial`] of its name; the seed says where it mounts.

use crate::{
    budget::Budget,
    image::{make_ext4, private_dir},
    layout::Layout,
    util::write_file,
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use vendetta_provision::{ImageUser, VolumeInfo};

/// Whose what a volume holds is, `UID:GID`, beside its labels.
const USER: &str = "dev.vendetta.user";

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
    let user = format!("{}:{}", owner.0, owner.1);
    let labels: BTreeMap<&str, &str> = labels
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .chain([(USER, user.as_str())])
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

/// Its labels and whose it is, `None` when there is no such volume.
pub fn info(layout: &Layout, name: &str) -> Result<Option<VolumeInfo>> {
    crate::disk::check_name(name)?;
    let path = layout.volume(name);
    if !path
        .try_exists()
        .with_context(|| format!("Looking for {}", path.display()))?
    {
        return Ok(None);
    }
    let mut labels: BTreeMap<String, String> = match std::fs::read(layout.volume_labels(name)) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error.into()),
    };
    let user = labels
        .remove(USER)
        .map(|user| {
            let (uid, gid) = user.split_once(':').context("Unexpected volume user")?;
            anyhow::Ok(ImageUser {
                uid: uid.parse()?,
                gid: gid.parse()?,
            })
        })
        .transpose()?;
    Ok(Some(VolumeInfo { labels, user }))
}

pub fn remove(layout: &Layout, name: &str) -> Result<()> {
    crate::disk::check_name(name)?;
    let _lock = crate::budget::lock(layout)?;
    for path in [layout.volume(name), layout.volume_labels(name)] {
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
