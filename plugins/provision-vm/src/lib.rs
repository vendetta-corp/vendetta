//! Sandboxes and hosts as a full VM under libvirt's session (QEMU/KVM): both provisioner contracts
//! (docs/plugins.md), on `vendetta-vm`. A stub until its track builds it.

use anyhow::{Result, bail};
use serde_json::Value;
use vendetta_provision::{Call, Provisioner, host::HostCall};

pub struct Libvirt;

impl Provisioner for Libvirt {
    fn call(&self, call: Call) -> Result<Value> {
        vendetta_vm::settings::VmSettings::from_call(call.settings.as_ref())?;
        bail!("{} not built yet", call.request.method())
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        vendetta_vm::settings::VmSettings::from_call(call.settings.as_ref())?;
        bail!("{} not built yet", call.request.method())
    }
}
