//! What both VM provisioners share (docs/dev/plans/vms.md): the VM folder and
//! its disk budget, the image pipeline from the sandbox's container image to a
//! VM's base, OS disks and volumes, the seed disk, and the guest agent's wire.
//! It names no VMM: `plugins/provision-vm` (libvirt) and
//! `plugins/provision-microvm` (Cloud Hypervisor) drive theirs.

pub mod budget;
pub mod disk;
pub mod guest;
pub mod image;
pub mod layout;
pub mod seed;
pub mod settings;
pub mod support;
pub mod volume;

/// What a stub of this crate answers until its track builds it.
pub(crate) const NOT_BUILT: &str = "not built yet (docs/dev/plans/vms.md)";
