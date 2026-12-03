//! `setup`: `vendetta-vms.service`, a user unit that connects to libvirt's
//! session at login (and with linger, at boot), whose daemon then starts
//! every VM marked to start: those not stopped by hand.

use anyhow::{Context, Result, bail};
use std::{path::PathBuf, process::Command, time::Duration};
use vendetta_provision::{bounded, find_on_path};

pub const UNIT: &str = "vendetta-vms.service";
/// The variable naming a stand-in `systemctl` for tests.
pub const TEST_SYSTEMCTL: &str = "VENDETTA_TEST_SYSTEMCTL";

/// The unit's text for libvirt `uri`, run with `virsh`.
pub fn unit(virsh: &str, uri: &str) -> String {
    format!(
        "[Unit]\n\
         Description=Vendetta's VMs: starts those marked to start\n\
         \n\
         [Service]\n\
         Type=oneshot\n\
         RemainAfterExit=yes\n\
         ExecStart={virsh} -c {uri} list --autostart --name\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

fn folder() -> Result<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(config) => Ok(PathBuf::from(config).join("systemd/user")),
        None => Ok(PathBuf::from(std::env::var_os("HOME").context("No HOME")?)
            .join(".config/systemd/user")),
    }
}

/// Writes the unit when it differs and enables it.
pub fn install(uri: &str) -> Result<()> {
    let virsh = find_on_path("virsh").context("virsh is not installed")?;
    let text = unit(&virsh.display().to_string(), uri);
    let path = folder()?.join(UNIT);
    let changed = std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str());
    if changed {
        std::fs::create_dir_all(path.parent().context("No folder")?)?;
        std::fs::write(&path, &text).with_context(|| format!("Write {}", path.display()))?;
    }
    let systemctl = |arguments: &[&str]| {
        let program = std::env::var_os(TEST_SYSTEMCTL).unwrap_or_else(|| "systemctl".into());
        let mut command = Command::new(program);
        command.arg("--user").args(arguments);
        bounded(command, Duration::from_secs(20)).context("Run systemctl")
    };
    if changed {
        systemctl(&["daemon-reload"])?;
    }
    let enabled = systemctl(&["is-enabled", UNIT])?.stdout.trim() == "enabled";
    if !enabled {
        let ran = systemctl(&["enable", UNIT])?;
        if !ran.success() {
            bail!("Enabling {UNIT} failed: {}", ran.stderr.trim());
        }
    }
    Ok(())
}
