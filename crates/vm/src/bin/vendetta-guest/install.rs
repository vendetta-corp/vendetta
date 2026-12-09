//! `install guest|host`, run once by the image build as root: the guest's
//! units and files (integrations/sandbox/guest), enabled, and the image's
//! environment, which a VM does not get from the image's config.

use anyhow::{Result, bail};
use std::{os::unix::fs::PermissionsExt, path::Path};

macro_rules! guest_file {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../integrations/sandbox/guest/",
            $name
        ))
    };
}

const SYSTEM: &[(&str, &str)] = &[
    (
        "vendetta-seed.service",
        guest_file!("vendetta-seed.service"),
    ),
    (
        "vendetta-guest.service",
        guest_file!("vendetta-guest.service"),
    ),
    (
        "vendetta-sandbox.service",
        guest_file!("vendetta-sandbox.service"),
    ),
    (
        "vendetta-enroll.service",
        guest_file!("vendetta-enroll.service"),
    ),
];
const USER_UNITS: &[(&str, &str)] = &[
    (
        "vendetta-worker.service",
        guest_file!("vendetta-worker.service"),
    ),
    (
        "vendetta-scheduler.service",
        guest_file!("vendetta-scheduler.service"),
    ),
];

/// What the build's environment holds that is the builder's, not the image's.
const NOT_IMAGE: &[&str] = &[
    "HOSTNAME",
    "HOME",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "TERM",
    "container",
    "USER",
    "LOGNAME",
    // The agent's ids, build arguments a build may pass on to RUN; bash, Fedora's
    // sh, holds UID read-only, so a login shell or tmux evaluating it fails.
    "UID",
    "GID",
];

fn write(path: &str, contents: &str, mode: u32) -> Result<()> {
    let path = Path::new(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    Ok(())
}

/// Enables `unit` for `target` as `systemctl enable` would, with no systemd running.
fn enable(folder: &str, unit: &str, target: &str) -> Result<()> {
    let wants = format!("{folder}/{target}.wants");
    std::fs::create_dir_all(&wants)?;
    let link = format!("{wants}/{unit}");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(format!("{folder}/{unit}"), link)?;
    Ok(())
}

fn disable(folder: &str, unit: &str, target: &str) {
    let _ = std::fs::remove_file(format!("{folder}/{target}.wants/{unit}"));
}

pub fn install(kind: &str) -> Result<()> {
    match kind {
        "guest" => guest(),
        "host" => host(),
        _ => bail!("install guest|host"),
    }
}

fn guest() -> Result<()> {
    const SYSTEMD: &str = "/etc/systemd/system";
    for (name, text) in SYSTEM {
        write(&format!("{SYSTEMD}/{name}"), text, 0o644)?;
    }
    enable(SYSTEMD, "vendetta-seed.service", "sysinit.target")?;
    enable(SYSTEMD, "vendetta-guest.service", "multi-user.target")?;
    enable(SYSTEMD, "vendetta-sandbox.service", "multi-user.target")?;
    write(
        "/etc/modules-load.d/vendetta.conf",
        guest_file!("modules-load.conf"),
        0o644,
    )?;
    write(
        "/etc/tmpfiles.d/vendetta.conf",
        guest_file!("tmpfiles.conf"),
        0o644,
    )?;
    let env: Vec<(String, String)> = std::env::vars()
        .filter(|(key, _)| !NOT_IMAGE.contains(&key.as_str()))
        .collect();
    write(
        super::boot::IMAGE_ENV,
        &serde_json::to_string_pretty(&env)?,
        0o644,
    )?;
    write(super::boot::KIND, "sandbox\n", 0o644)?;
    Ok(())
}

fn host() -> Result<()> {
    const SYSTEMD: &str = "/etc/systemd/system";
    const USER: &str = "/etc/systemd/user";
    disable(SYSTEMD, "vendetta-sandbox.service", "multi-user.target");
    enable(SYSTEMD, "vendetta-enroll.service", "multi-user.target")?;
    for (name, text) in USER_UNITS {
        write(&format!("{USER}/{name}"), text, 0o644)?;
        enable(USER, name, "default.target")?;
    }
    // The worker runs with no one logged in.
    write("/var/lib/systemd/linger/agent", "", 0o644)?;
    // The worker's state, and the enrollment's mark, on the home disk.
    let lib = Path::new("/var/lib/vendetta");
    if lib.exists() || lib.is_symlink() {
        std::fs::remove_dir_all(lib).or_else(|_| std::fs::remove_file(lib))?;
    }
    std::os::unix::fs::symlink("/home/.vendetta", lib)?;
    // A host's commands are not a sandbox's: no proxy sockets, its own login.
    write(
        super::boot::IMAGE_ENV,
        &serde_json::to_string_pretty(&[
            (
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            ),
            ("LANG", "C.UTF-8"),
        ])?,
        0o644,
    )?;
    write(super::boot::KIND, "host\n", 0o644)?;
    Ok(())
}
