//! What the core asks of the VM folder and the VM provisioners themselves:
//! their programs with `[vms]` as settings, which kinds run here, the
//! budget, and `vendetta vm prune`. Disks, bases, and VMMs are theirs
//! (`crates/vm`, `plugins/provision-{vm,microvm}`).

use anyhow::{Context, Result};
use std::path::Path;
use vendetta_protocol::rpc::hosts::{VmBudget, VmKind, VmSize};
use vendetta_provision::Driver;
use vendetta_provision::vm_settings::VmSettings;
use vendetta_vm::{budget::Budget, layout::Layout};

/// The VM kinds, each its provisioner's name.
pub const KINDS: [&str; 2] = vendetta_base::settings::sandboxes::VM_RUNTIMES;

/// How long a quick host call may take: below the worker's heartbeat limit.
pub const QUICK: std::time::Duration = std::time::Duration::from_secs(30);

/// Provisioner `kind`, beside this executable or on `PATH`, given `[vms]`
/// when it is a VM's.
pub fn driver(settings: &VmSettings, kind: &str) -> Result<Driver> {
    let mut driver = Driver::find(kind, beside().as_deref(), None)?;
    if KINDS.contains(&kind) {
        driver.settings = Some(serde_json::to_value(settings)?);
    }
    Ok(driver)
}

/// The folder this executable is in, whose provisioners come first.
pub(super) fn beside() -> Option<std::path::PathBuf> {
    let path = std::env::current_exe().ok()?;
    path.parent().map(Path::to_path_buf)
}

/// `[vms]`'s sizes, all three.
pub fn defaults(settings: &VmSettings) -> VmSize {
    VmSize {
        cpus: Some(settings.cpus),
        memory: Some(settings.memory.clone()),
        disk: Some(settings.disk.clone()),
    }
}

/// The VM folder's bytes: allocated, the budget, and what is left; the
/// budget alone while nothing is there to measure.
pub fn budget(settings: &VmSettings) -> VmBudget {
    let total = vendetta_provision::vm_settings::bytes(&settings.budget).unwrap_or_default();
    let measured = settings
        .dir()
        .ok()
        .filter(|dir| dir.is_dir())
        .and_then(|dir| {
            Budget::from_settings(settings)
                .and_then(|budget| budget.report(&Layout::new(dir)))
                .ok()
        });
    match measured {
        Some(report) => VmBudget {
            used: report.used,
            total: report.total,
            free: report.free,
        },
        None => VmBudget {
            used: 0,
            total,
            free: total,
        },
    }
}

/// Each VM kind's host support, as its provisioner's host `describe` says;
/// one not installed says so.
pub fn kinds(settings: &VmSettings) -> Vec<VmKind> {
    KINDS
        .iter()
        .map(|kind| {
            let described = driver(settings, kind).and_then(|driver| {
                driver.host::<vendetta_provision::host::HostDescription>(
                    vendetta_provision::host::HostRequest::Describe,
                    QUICK,
                )
            });
            let (available, reason) = match described {
                Ok(description) => (description.support.available, description.support.reason),
                Err(error) => (false, Some(format!("{error:#}"))),
            };
            VmKind {
                kind: (*kind).to_owned(),
                available,
                reason,
                defaults: defaults(settings),
                run: None,
            }
        })
        .collect()
}

/// Removes every base no disk backs: the bytes freed. None while there is
/// no VM folder.
pub fn prune(settings: &VmSettings) -> Result<u64> {
    let dir = settings.dir()?;
    if !dir.is_dir() {
        return Ok(0);
    }
    vendetta_vm::image::prune(&Layout::new(dir)).context("Pruning VM bases")
}

/// `vendetta vm prune`.
pub(crate) fn prune_command(config: Option<std::path::PathBuf>) -> Result<()> {
    let config = vendetta_base::config::Config::load(config)?;
    let freed = prune(&config.vms)?;
    println!("Freed {} MiB of VM bases nothing uses", freed >> 20);
    let budget = budget(&config.vms);
    println!(
        "{} of {} used in {}",
        gib(budget.used),
        gib(budget.total),
        config.vms.dir
    );
    Ok(())
}

pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30))
}
