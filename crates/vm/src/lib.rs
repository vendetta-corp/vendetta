//! What both VM provisioners share (docs/dev/plans/vms.md): the VM folder and
//! its disk budget, the image pipeline from the sandbox's container image to a
//! VM's base, OS disks and volumes, the seed disk, and the guest agent's wire.
//! It names no VMM: `plugins/provision-vm` (libvirt) and
//! `plugins/provision-microvm` (Cloud Hypervisor) drive theirs.

/// The guest agent runs inside a Linux guest only.
#[cfg(target_os = "linux")]
pub mod agent;
pub mod backend;
pub mod budget;
pub mod disk;
pub mod guest;
pub mod image;
pub mod layout;
pub mod making;
pub mod net;
pub mod seed;
pub mod support;
pub mod volume;

mod tar;
mod util;

pub use util::allocated;

/// mke2fs, debugfs, and the agent: Linux.
#[cfg(all(test, target_os = "linux"))]
mod tests;
