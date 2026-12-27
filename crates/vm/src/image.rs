//! The image pipeline: a container image (the `guest` or `host` target) to a
//! VM's base, once per image id. A never-started container of it is exported
//! and `mke2fs -d` makes a sparse raw ext4 of the tar, with no root and every
//! owner kept; its kernel and initramfs are copied out of
//! `/usr/lib/modules/VERSION` (Fedora bootc's layout).

use crate::{
    budget::{self, Budget},
    layout::Layout,
    util::{QUICK, WHOLE_IMAGE, allocated, run, write_file},
    volume::hash,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The least a base's filesystem holds; the OS disk grows it to its own size.
pub const MIN_ROOTFS: u64 = 4 << 30;
/// A base's files.
pub const ROOTFS: &str = "rootfs.raw";
pub const KERNEL: &str = "vmlinuz";
pub const INITRD: &str = "initrd.img";
const META: &str = "meta.json";

/// The labels CI puts on the images (`integrations/sandbox/Dockerfile`).
const SOURCES_LABEL: &str = "dev.vendetta.sources";
const COMMIT_LABEL: &str = "org.opencontainers.image.revision";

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

impl Images {
    /// `[vms] images`, a program on `PATH` or a path.
    pub fn from_settings(settings: &vendetta_provision::vm_settings::VmSettings) -> Result<Self> {
        let program = if settings.images.contains('/') {
            PathBuf::from(&settings.images)
        } else {
            vendetta_provision::find_on_path(&settings.images)
                .with_context(|| format!("{} is not installed ([vms] images)", settings.images))?
        };
        Ok(Self { program })
    }

    /// `reference`'s id, labels, and size unpacked (0 when the runtime does
    /// not say); `None` when there is no such image.
    fn inspect(&self, reference: &str) -> Result<Option<(String, serde_json::Value, u64)>> {
        let mut command = vendetta_instance::command(&self.program);
        command.args(["image", "inspect", reference]);
        let ran = vendetta_provision::bounded_whole(command, QUICK).context("image inspect")?;
        if !ran.success() {
            return Ok(None);
        }
        let found: serde_json::Value =
            serde_json::from_str(&ran.stdout).context("A malformed image inspect")?;
        let image = &found[0];
        let Some(id) = image["Id"].as_str() else {
            return Ok(None);
        };
        // Podman has them at the top too; Docker only in the config.
        let labels = match &image["Config"]["Labels"] {
            serde_json::Value::Object(_) => image["Config"]["Labels"].clone(),
            _ => image["Labels"].clone(),
        };
        let size = image["Size"].as_u64().unwrap_or(0);
        Ok(Some((id.to_owned(), labels, size)))
    }
}

/// `image_id`'s base, made when missing (within the budget). A tag names its
/// image too; the base is kept by the image's id.
pub fn base_for(layout: &Layout, budget: &Budget, images: &Images, image_id: &str) -> Result<Base> {
    let (id, labels, size) = images
        .inspect(image_id)?
        .with_context(|| format!("No image {image_id}"))?;
    if let Some(base) = base(layout, &id)? {
        return Ok(base);
    }
    let lock = budget.lock(layout)?;
    // Another call may have made it while this one waited.
    if let Some(base) = base(layout, &id)? {
        return Ok(base);
    }
    // The export's tar and the filesystem made from it are each about the
    // image's size, both there until the tar goes: refused before exporting.
    budget.check(&lock, layout, size.saturating_mul(2))?;
    let dir = layout.base(&id);
    let partial = dir.with_file_name(format!(
        ".{}.partial",
        dir.file_name().unwrap_or_default().to_string_lossy()
    ));
    let _ = std::fs::remove_dir_all(&partial);
    private_dir(&partial)?;
    let made = (|| -> Result<()> {
        let label = |name: &str| labels[name].as_str().unwrap_or_default().to_owned();
        let tar = partial.join("rootfs.tar");
        export(images, &id, &container(&dir), &tar)?;
        let content = std::fs::metadata(&tar)?.len();
        let size = (content / 2 * 3).max(MIN_ROOTFS).next_multiple_of(1 << 20);
        budget.check(&lock, layout, content)?;
        let kernel = boot_files(&tar, &partial)?;
        make_ext4(&partial.join(ROOTFS), size, (0, 0), Some(&tar), "rootfs")?;
        std::fs::remove_file(&tar)?;
        let meta = BaseMeta {
            image_id: id.clone(),
            sources: label(SOURCES_LABEL),
            commit: label(COMMIT_LABEL),
            kernel,
        };
        write_file(
            &partial.join(META),
            &serde_json::to_vec_pretty(&meta)?,
            0o600,
        )?;
        std::fs::rename(&partial, &dir)?;
        Ok(())
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    // A refusal keeps its first word for the core to read.
    if let Err(error) = made {
        if error.to_string().starts_with(budget::ERROR) {
            return Err(error);
        }
        return Err(error.context(format!("Making the VM base of {image_id}")));
    }
    base(layout, &id)?.context("The base vanished")
}

/// The base of `image_id` when made.
pub fn base(layout: &Layout, image_id: &str) -> Result<Option<Base>> {
    read_base(&layout.base(image_id))
}

fn read_base(dir: &Path) -> Result<Option<Base>> {
    let meta = match std::fs::read(dir.join(META)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("A malformed {}", dir.join(META).display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(Some(Base {
        dir: dir.to_path_buf(),
        rootfs: dir.join(ROOTFS),
        kernel: dir.join(KERNEL),
        initrd: dir.join(INITRD),
        meta,
    }))
}

/// Every base made, by image id.
pub fn bases(layout: &Layout) -> Result<Vec<Base>> {
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(layout.root().join("bases")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        if let Some(base) = read_base(&entry?.path())? {
            found.push(base);
        }
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(found)
}

/// Removes every base no disk backs, and what a failed make left; the bytes
/// freed.
pub fn prune(layout: &Layout) -> Result<u64> {
    let _lock = budget::lock(layout)?;
    let backed = crate::disk::backing_bases(layout)?;
    let mut freed = 0;
    let entries = match std::fs::read_dir(layout.root().join("bases")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let path = entry?.path();
        if backed.iter().any(|dir| dir == &path) {
            continue;
        }
        freed += allocated(&path)?;
        std::fs::remove_dir_all(&path).with_context(|| format!("Removing {}", path.display()))?;
    }
    Ok(freed)
}

/// The container the base in `dir` is exported from: the base's own, as another VM
/// folder may make one of the same image, so that the next call finds one that a cut
/// call left.
fn container(dir: &Path) -> String {
    format!("vendetta-base-{:08x}", hash(&dir.to_string_lossy()))
}

/// The flat filesystem of `image`, whiteouts applied, as a tar at `tar`, through
/// `container`.
fn export(images: &Images, image: &str, container: &str, tar: &Path) -> Result<()> {
    // There may be none; one that stays has `create` say so.
    let remove = || run(&images.program, ["rm", "-f", container], QUICK);
    let _ = remove();
    run(
        &images.program,
        ["create", "--name", container, image],
        QUICK,
    )?;
    let exported = run(
        &images.program,
        [
            "export".as_ref(),
            "-o".as_ref(),
            tar.as_os_str(),
            container.as_ref(),
        ],
        WHOLE_IMAGE,
    );
    let removed = remove();
    exported?;
    removed?;
    Ok(())
}

/// Copies the newest kernel's `usr/lib/modules/VERSION/{vmlinuz,initramfs.img}`
/// out of the tar into `dir`; the kernel's version.
fn boot_files(tar: &Path, dir: &Path) -> Result<String> {
    let names = run("tar", ["-tf".as_ref(), tar.as_os_str()], WHOLE_IMAGE)?;
    let entry = |version: &str, file: &str| {
        let wanted = format!("usr/lib/modules/{version}/{file}");
        names
            .lines()
            .find(|name| name.strip_prefix("./").unwrap_or(name) == wanted)
            .map(str::to_owned)
    };
    let mut versions: Vec<&str> = names
        .lines()
        .filter_map(|name| {
            let bare = name.strip_prefix("./").unwrap_or(name);
            let version = bare
                .strip_prefix("usr/lib/modules/")?
                .strip_suffix("/vmlinuz")?;
            (!version.is_empty() && !version.contains('/')).then_some(version)
        })
        .collect();
    versions.sort_by(|a, b| compare_versions(a, b));
    let Some(version) = versions.pop().map(str::to_owned) else {
        bail!("The image has no kernel in /usr/lib/modules: build its guest target");
    };
    let kernel = entry(&version, "vmlinuz").context("vmlinuz")?;
    let initrd = entry(&version, "initramfs.img")
        .with_context(|| format!("The image has no /usr/lib/modules/{version}/initramfs.img"))?;
    // A bootc image's are hard links into its ostree repository: the files they
    // link to come out too, before them.
    let verbose = run("tar", ["-tvf".as_ref(), tar.as_os_str()], WHOLE_IMAGE)?;
    let mut members = Vec::new();
    for name in [&kernel, &initrd] {
        if let Some(target) = link_target(&verbose, name) {
            members.push(target);
        }
        members.push(name.clone());
    }
    let unpacked = dir.join("boot");
    std::fs::create_dir(&unpacked)?;
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "-xf".as_ref(),
        tar.as_os_str(),
        "-C".as_ref(),
        unpacked.as_os_str(),
        "--no-same-owner".as_ref(),
    ];
    args.extend(members.iter().map(std::ffi::OsStr::new));
    run("tar", args, WHOLE_IMAGE)?;
    std::fs::rename(unpacked.join(&kernel), dir.join(KERNEL))?;
    std::fs::rename(unpacked.join(&initrd), dir.join(INITRD))?;
    std::fs::remove_dir_all(&unpacked)?;
    for file in [KERNEL, INITRD] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(version)
}

/// What `name` is a hard link to in a `tar -tv` listing (`NAME link to TARGET`).
fn link_target(verbose: &str, name: &str) -> Option<String> {
    let marker = format!(" {name} link to ");
    verbose.lines().find_map(|line| {
        let at = line.find(&marker)?;
        Some(line[at + marker.len()..].to_owned())
    })
}

/// Kernel versions compared by their numbers: `6.18.2` after `6.9.0`.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<(u64, String)> {
        v.split(|c: char| !c.is_ascii_alphanumeric())
            .map(|part| (part.parse().unwrap_or(0), part.to_owned()))
            .collect()
    };
    parts(a).cmp(&parts(b))
}

/// Where the disk of `path` is while its filesystem is made.
pub(crate) fn aside(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        ".{}.making",
        path.file_name().unwrap_or_default().to_string_lossy()
    ))
}

/// A sparse ext4 of `size` at `path`, its root owned by `owner`, filled from
/// `tar` when given (owners and modes as the tar has them). Made aside and
/// moved in whole: a disk at `path` is one mke2fs finished. One maker at a
/// time, its caller's to see to.
pub(crate) fn make_ext4(
    path: &Path,
    size: u64,
    owner: (u32, u32),
    tar: Option<&Path>,
    label: &str,
) -> Result<()> {
    ensure!(size >= 1 << 20, "A disk under 1 MiB");
    ensure!(!path.exists(), "{} exists", path.display());
    use std::os::unix::fs::OpenOptionsExt;
    let aside = aside(path);
    let _ = std::fs::remove_file(&aside);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&aside)
        .with_context(|| format!("Making {}", path.display()))?;
    file.set_len(size)?;
    drop(file);
    let mut args: Vec<std::ffi::OsString> = vec![
        "-q".into(),
        "-F".into(),
        "-t".into(),
        "ext4".into(),
        "-L".into(),
        label.into(),
        "-E".into(),
        format!(
            "root_owner={}:{},lazy_itable_init=1,lazy_journal_init=1",
            owner.0, owner.1
        )
        .into(),
    ];
    if let Some(tar) = tar {
        tar_input()?;
        args.push("-d".into());
        args.push(tar.into());
    }
    args.push(aside.clone().into());
    let made = run("mke2fs", &args, WHOLE_IMAGE).and_then(|_| {
        std::fs::rename(&aside, path).with_context(|| format!("Making {}", path.display()))
    });
    if made.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    made
}

/// Fails unless this host's mke2fs takes a tarball for `-d`: 1.47.1 or newer.
fn tar_input() -> Result<()> {
    let mut command = vendetta_instance::command("mke2fs");
    command.arg("-V");
    let version = vendetta_provision::bounded(command, QUICK)?
        .stderr
        .split_whitespace()
        .skip_while(|word| *word != "mke2fs")
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let parts: Vec<u32> = version
        .split('.')
        .map(|part| {
            part.trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .unwrap_or(0)
        })
        .collect();
    ensure!(
        parts.as_slice() >= [1, 47, 1].as_slice(),
        "A VM's disk is made from its image by mke2fs 1.47.1 or newer (e2fsprogs); this host's is {}",
        if version.is_empty() {
            "unknown"
        } else {
            &version
        }
    );
    Ok(())
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Making {}", path.display()))
}
