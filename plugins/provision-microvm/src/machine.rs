//! One micro VM as this plugin keeps it: its record beside its disks
//! (`disks/NAME/microvm.json`, 0600: it holds the guest agent's token), the
//! Cloud Hypervisor argv made from it, and the user unit that boots it.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use vendetta_vm::{layout::Layout, seed::Seed};

/// The record's file in the VM's folder.
pub const RECORD: &str = "microvm.json";
/// The kernel command line of the guest boot contract (docs/dev/plans/vms.md).
pub const CMDLINE: &str = "root=/dev/vda rw console=ttyS0 quiet selinux=0";
/// The guest's vsock CID: hybrid vsock is private to each VM.
pub const CID: u32 = 3;
/// The home disk's virtio serial on a host.
pub const HOME_SERIAL: &str = "home";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Sandbox,
    Host,
    /// A throwaway VM for one `run_once`, removed after it.
    Once,
}

/// A disk after the OS disk: the seed, volumes, a host's home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Disk {
    pub path: PathBuf,
    pub serial: String,
    #[serde(default)]
    pub readonly: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub kind: Kind,
    pub cpus: u32,
    /// RAM in bytes.
    pub memory: u64,
    /// The OS disk's most, in bytes.
    pub disk: u64,
    /// The image id its OS disk was made from.
    pub image: String,
    /// Who `exec` runs as unless named: the image's user in a sandbox,
    /// `root` on a host.
    pub user: String,
    pub kernel: PathBuf,
    pub initrd: PathBuf,
    /// The base's raw ext4, the OS disk's backing file: landlock lets the
    /// VMM read it.
    pub rootfs: PathBuf,
    pub os: PathBuf,
    pub disks: Vec<Disk>,
    /// Its sockets: `vsock.sock` (the guest agent), `passt.sock`, `api.sock`.
    pub runtime: PathBuf,
    /// The seed as written, its enrollment left out once it ran.
    pub seed: Seed,
    /// Its worker joined the coordinator (a host's).
    #[serde(default)]
    pub enrolled: bool,
    /// The VMM and passt `boot` runs: what `[vms]` named, or `PATH` gave, at
    /// the last start; `PATH`'s when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hypervisor: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passt: Option<PathBuf>,
    /// It has a network: passt beside it.
    #[serde(default = "yes")]
    pub network: bool,
}

fn yes() -> bool {
    true
}

impl Machine {
    pub fn path(layout: &Layout, name: &str) -> PathBuf {
        layout.disks(name).join(RECORD)
    }

    pub fn exists(layout: &Layout, name: &str) -> bool {
        Self::path(layout, name).is_file()
    }

    pub fn read(layout: &Layout, name: &str) -> Result<Self> {
        let path = Self::path(layout, name);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("No micro VM {name} ({} is missing)", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("A malformed {}", path.display()))
    }

    /// `None` when there is no such VM.
    pub fn find(layout: &Layout, name: &str) -> Result<Option<Self>> {
        if Self::exists(layout, name) {
            Self::read(layout, name).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Written whole, 0600, replacing the last.
    pub fn write(&self, layout: &Layout, name: &str) -> Result<()> {
        let path = Self::path(layout, name);
        let folder = path.parent().context("A record with no folder")?;
        std::fs::create_dir_all(folder)?;
        let staged = folder.join(format!(".{RECORD}.new"));
        let _ = std::fs::remove_file(&staged);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged)
            .with_context(|| format!("Write {}", staged.display()))?;
        file.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&staged, &path)?;
        Ok(())
    }

    /// Every VM of `kind` in the folder, by name.
    pub fn all(layout: &Layout, kind: Kind) -> Result<Vec<(String, Self)>> {
        let folder = layout.root().join("disks");
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context(format!("Read {}", folder.display())),
        };
        let mut found = Vec::new();
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if let Some(machine) = Self::find(layout, &name)?
                && machine.kind == kind
            {
                found.push((name, machine));
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(found)
    }

    pub fn vsock(&self) -> PathBuf {
        self.runtime.join("vsock.sock")
    }

    pub fn passt_socket(&self) -> PathBuf {
        self.runtime.join("passt.sock")
    }

    pub fn api_socket(&self) -> PathBuf {
        self.runtime.join("api.sock")
    }

    /// Cloud Hypervisor's arguments: direct kernel boot, the OS disk first,
    /// passt's vhost-user socket, hybrid vsock, a balloon that gives back
    /// what the guest frees, the serial console on stdout (the unit's
    /// journal), seccomp and landlock on.
    pub fn hypervisor_args(&self) -> Vec<String> {
        let mib = self.memory.div_ceil(1 << 20).max(128);
        let mut disks = vec![format!(
            "path={},image_type=qcow2,backing_files=on",
            self.os.display()
        )];
        disks.extend(self.disks.iter().map(|disk| {
            format!(
                "path={},image_type=raw,serial={}{}",
                disk.path.display(),
                disk.serial,
                if disk.readonly { ",readonly=on" } else { "" }
            )
        }));
        let mut args: Vec<String> = vec![
            "--kernel".into(),
            self.kernel.display().to_string(),
            "--initramfs".into(),
            self.initrd.display().to_string(),
            "--cmdline".into(),
            CMDLINE.into(),
            "--cpus".into(),
            format!("boot={}", self.cpus.max(1)),
            // vhost-user networking needs the guest's memory shared with passt.
            "--memory".into(),
            format!("size={mib}M,shared=on"),
            "--balloon".into(),
            "size=0,free_page_reporting=on".into(),
            "--disk".into(),
        ];
        args.extend(disks);
        if self.network {
            args.extend([
                "--net".into(),
                format!("vhost_user=true,socket={}", self.passt_socket().display()),
            ]);
        }
        args.extend([
            "--vsock".into(),
            format!("cid={CID},socket={}", self.vsock().display()),
            "--api-socket".into(),
            format!("path={}", self.api_socket().display()),
            "--serial".into(),
            "tty".into(),
            "--console".into(),
            "off".into(),
            "--seccomp".into(),
            "true".into(),
            "--landlock".into(),
            // The VMM opens what its own options name; the backing file is
            // opened by the qcow2 layer and needs its own rule.
            "--landlock-rules".into(),
            format!("path={},access=r", self.rootfs.display()),
        ]);
        args
    }
}

/// A VM's name: a unit instance, a hostname, and a folder.
pub fn valid_name(name: &str) -> Result<&str> {
    ensure!(
        !name.is_empty()
            && name.len() <= 63
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            && !name.starts_with('-'),
        "Not a VM name: {name:?} (letters, digits, - and _, at most 63)"
    );
    Ok(name)
}

/// The user unit of VM `name`.
pub fn unit(name: &str) -> String {
    format!("vendetta-microvm@{name}.service")
}

/// The slice a check under tests/slot keeps its VMs in (`VENDETTA_TEST_SLICE`),
/// so they share its CPU cap; none outside a check, or for a name that is not a slice's.
pub fn test_slice() -> Option<String> {
    std::env::var("VENDETTA_TEST_SLICE").ok().filter(|slice| {
        slice.ends_with(".slice")
            && slice
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

/// The unit's text: `boot` runs passt and the VMM in it, so both are in
/// its cgroup and stop with it. It restarts on a crash, not when the guest
/// powers off, and starts with the user's manager while enabled. `slice`
/// places it in that slice instead of the manager's default.
pub fn unit_text(this: &Path, dir: &Path, name: &str, slice: Option<&str>) -> String {
    let exec = [
        quote(&this.display().to_string()),
        "boot".into(),
        "--dir".into(),
        quote(&dir.display().to_string()),
        quote(name),
    ]
    .join(" ");
    let slice = slice
        .map(|slice| format!("Slice={slice}\n"))
        .unwrap_or_default();
    format!(
        "# Written by vendetta-provision-microvm; replaced at each start.\n\
         [Unit]\n\
         Description=Vendetta micro VM {name}\n\
         StartLimitIntervalSec=120\n\
         StartLimitBurst=5\n\
         \n\
         [Service]\n\
         Type=simple\n\
         UMask=0077\n\
         ExecStart={exec}\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         KillMode=control-group\n\
         TimeoutStopSec=20\n\
         {slice}\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

/// A word on a unit's command line: quoted, with systemd's specifiers and
/// variables escaped.
fn quote(word: &str) -> String {
    let mut quoted = String::from("\"");
    for character in word.chars() {
        match character {
            '"' | '\\' => {
                quoted.push('\\');
                quoted.push(character);
            }
            '%' => quoted.push_str("%%"),
            '$' => quoted.push_str("$$"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

/// The runtime folder, 0700, emptied of last boot's sockets.
pub fn prepare_runtime(machine: &Machine) -> Result<()> {
    std::fs::create_dir_all(&machine.runtime)
        .with_context(|| format!("Create {}", machine.runtime.display()))?;
    std::fs::set_permissions(&machine.runtime, std::fs::Permissions::from_mode(0o700))?;
    for entry in std::fs::read_dir(&machine.runtime)? {
        let path = entry?.path();
        if !path.is_dir() {
            std::fs::remove_file(&path).with_context(|| format!("Remove {}", path.display()))?;
        }
    }
    Ok(())
}

/// Removes the runtime folder, if any.
pub fn remove_runtime(machine: &Machine) -> Result<()> {
    match std::fs::remove_dir_all(&machine.runtime) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            bail!("Remove {}: {error}", machine.runtime.display())
        }
        _ => Ok(()),
    }
}
