//! Sandboxes and hosts as a Cloud Hypervisor micro VM under a systemd user unit, networked by passt: both provisioner contracts
//! (docs/plugins.md), on `vendetta-vm`. A stub until its track builds it.

use anyhow::{Result, bail};
use serde_json::Value;
use vendetta_provision::{Call, Provisioner, host::HostCall};

pub struct CloudHypervisor;

impl Provisioner for CloudHypervisor {
    fn call(&self, call: Call) -> Result<Value> {
        vendetta_vm::settings::VmSettings::from_call(call.settings.as_ref())?;
        bail!("{} not built yet", call.request.method())
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        vendetta_vm::settings::VmSettings::from_call(call.settings.as_ref())?;
        bail!("{} not built yet", call.request.method())
    }
}
