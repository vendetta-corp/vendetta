//! A VM's disks: its OS disk, a qcow2 overlay on its base capped at `size`,
//! and a host's home disk; and the folder's labels.

use crate::{
    budget::{self, Budget},
    image::{Base, make_ext4, private_dir},
    layout::Layout,
    util::{QUICK, allocated as allocated_in, run, write_file},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// A VM's files in its folder.
pub const OS: &str = "os.qcow2";
pub const HOME: &str = "home.img";
const LABELS: &str = "labels.json";

/// What a new overlay allocates before the guest writes, at most.
const OVERLAY: u64 = 1 << 20;

/// Makes `name`'s folder and has `write` put its provisioner's record there, so that no
/// disk is ever in a folder that does not say whose it is. The VMs of both provisioners
/// are here: a folder with anything in it is refused, whoever's it is.
pub fn claim(layout: &Layout, name: &str, write: impl FnOnce() -> Result<()>) -> Result<()> {
    check_name(name)?;
    let _lock = budget::lock(layout)?;
    let dir = layout.disks(name);
    // Goes only when empty.
    let _ = std::fs::remove_dir(&dir);
    ensure!(!dir.exists(), "{name} already exists: {}", dir.display());
    private_dir(&dir)?;
    write().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&dir);
    })
}

/// Makes `name`'s OS disk on `base`, replacing one there (a recreate).
pub fn os_disk(
    layout: &Layout,
    budget: &Budget,
    name: &str,
    base: &Base,
    size: u64,
) -> Result<PathBuf> {
    check_name(name)?;
    let lock = budget.lock(layout)?;
    budget.check(&lock, layout, OVERLAY)?;
    let dir = layout.disks(name);
    private_dir(&dir)?;
    let size = size.max(std::fs::metadata(&base.rootfs)?.len());
    let path = dir.join(OS);
    let partial = dir.join(format!(".{OS}.partial"));
    let _ = std::fs::remove_file(&partial);
    let backing = std::fs::canonicalize(&base.rootfs)?;
    let made = run(
        "qemu-img",
        [
            "create".as_ref(),
            "-q".as_ref(),
            "-f".as_ref(),
            "qcow2".as_ref(),
            "-F".as_ref(),
            "raw".as_ref(),
            "-b".as_ref(),
            backing.as_os_str(),
            partial.as_os_str(),
            size.to_string().as_ref(),
        ],
        QUICK,
    )
    .and_then(|_| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&partial, &path)?;
        Ok(())
    });
    if made.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    made.with_context(|| format!("Making {name}'s OS disk"))?;
    Ok(path)
}

/// Makes a host's home disk: sparse ext4 of `size`, owned by `owner` at its root.
/// One already there is kept: it holds the host's state.
pub fn home_disk(
    layout: &Layout,
    budget: &Budget,
    name: &str,
    owner: (u32, u32),
    size: u64,
) -> Result<PathBuf> {
    check_name(name)?;
    let lock = budget.lock(layout)?;
    let dir = layout.disks(name);
    let path = dir.join(HOME);
    if path.exists() {
        return Ok(path);
    }
    budget.check(&lock, layout, OVERLAY)?;
    private_dir(&dir)?;
    make_ext4(&path, size, owner, None, "home")?;
    Ok(path)
}

pub fn write_labels(layout: &Layout, name: &str, labels: &[(String, String)]) -> Result<()> {
    check_name(name)?;
    let dir = layout.disks(name);
    private_dir(&dir)?;
    let labels: BTreeMap<&str, &str> = labels
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    write_file(
        &dir.join(LABELS),
        &serde_json::to_vec_pretty(&labels)?,
        0o600,
    )
}

pub fn labels(layout: &Layout, name: &str) -> Result<BTreeMap<String, String>> {
    check_name(name)?;
    match std::fs::read(layout.disks(name).join(LABELS)) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error.into()),
    }
}

/// The image id `name`'s OS disk was made from.
pub fn image_of(layout: &Layout, name: &str) -> Result<Option<String>> {
    check_name(name)?;
    let Some(rootfs) = backing(&layout.disks(name).join(OS))? else {
        return Ok(None);
    };
    let Some(dir) = rootfs.parent() else {
        return Ok(None);
    };
    match std::fs::read(dir.join("meta.json")) {
        Ok(bytes) => {
            let meta: crate::image::BaseMeta = serde_json::from_slice(&bytes)?;
            Ok(Some(meta.image_id))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Allocated bytes of `name`'s disks.
pub fn allocated(layout: &Layout, name: &str) -> Result<u64> {
    check_name(name)?;
    allocated_in(&layout.disks(name))
}

/// Removes `name`'s folder and everything in it, the records (`.json`) last: a removal
/// cut before its end leaves no disk in a folder that does not say whose it is.
pub fn remove(layout: &Layout, name: &str) -> Result<()> {
    check_name(name)?;
    let _lock = budget::lock(layout)?;
    let dir = layout.disks(name);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let record = path
            .extension()
            .is_some_and(|extension| extension == "json");
        if !record && !entry.file_type()?.is_dir() {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(std::fs::remove_dir_all(&dir)?)
}

/// Every VM with a folder, by name.
pub fn names(layout: &Layout) -> Result<Vec<String>> {
    let mut found = Vec::new();
    match std::fs::read_dir(layout.root().join("disks")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && let Some(name) = entry.file_name().to_str()
                    && !name.starts_with('.')
                {
                    found.push(name.to_owned());
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    found.sort();
    Ok(found)
}

/// The base folders some OS disk backs onto.
pub(crate) fn backing_bases(layout: &Layout) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for name in names(layout)? {
        if let Some(rootfs) = backing(&layout.disks(&name).join(OS))?
            && let Some(dir) = rootfs.parent()
        {
            found.push(dir.to_path_buf());
        }
    }
    let bases = layout.root().join("bases");
    let bases = std::fs::canonicalize(&bases).unwrap_or(bases);
    // Backing paths are canonical; the bases folder's entries as listed.
    Ok(found
        .into_iter()
        .map(|dir| match dir.strip_prefix(&bases) {
            Ok(rest) => layout.root().join("bases").join(rest),
            Err(_) => dir,
        })
        .collect())
}

/// A qcow2's backing file, read from its header; `None` for none or no file.
pub fn backing(path: &Path) -> Result<Option<PathBuf>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut header = [0u8; 20];
    file.read_exact(&mut header)
        .with_context(|| format!("Reading {}", path.display()))?;
    ensure!(
        &header[..4] == b"QFI\xfb",
        "{} is not a qcow2",
        path.display()
    );
    let offset = u64::from_be_bytes(header[8..16].try_into()?);
    let size = u32::from_be_bytes(header[16..20].try_into()?) as usize;
    if offset == 0 || size == 0 {
        return Ok(None);
    }
    ensure!(size <= 4096, "A malformed qcow2 backing name");
    let mut name = vec![0u8; size];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut name)?;
    use std::os::unix::ffi::OsStringExt;
    let backing = PathBuf::from(std::ffi::OsString::from_vec(name));
    Ok(Some(match path.parent() {
        Some(parent) if backing.is_relative() => parent.join(backing),
        _ => backing,
    }))
}

/// A VM's name is a folder name: no `/`, no leading dot.
pub(crate) fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "Not a VM name: {name:?}"
    );
    Ok(())
}
