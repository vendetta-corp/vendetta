//! `vendetta-provision-ssh`: machines on a box reached over SSH, in the box's
//! Docker or Podman, through the same CLI subset as on this computer. The
//! box is a call's `settings` (`[machines.boxes.NAME]`). A box that runs its
//! own Vendetta is attached to instead (`attached.rs`).

mod attached;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use vendetta_provision::{Call, Provisioner, Request};
use vendetta_provision_docker::{Kind, Runtime, ssh};

struct Boxes;

impl Provisioner for Boxes {
    fn call(&self, call: Call) -> Result<Value> {
        let settings: ssh::Settings = serde_json::from_value(
            call.settings
                .clone()
                .context("A box's call carries its settings")?,
        )
        .context("A box's settings")?;
        if settings.vendetta {
            let deadline = call.deadline();
            return attached::Attached::new(&settings)?.call(call.request, deadline);
        }
        let kind = match settings.runtime.as_str() {
            "docker" => Kind::Docker,
            "podman" => Kind::Podman,
            other => bail!("A box runs docker or podman, not {other}"),
        };
        let runtime = Runtime {
            kind,
            program: settings
                .runtime_path
                .clone()
                .map_or_else(|| PathBuf::from(kind.program()), PathBuf::from),
            ssh: Some(ssh::Ssh::new(&settings)?),
        };
        let deadline = call.deadline();
        match call.request {
            // A box's restart unit is its own owner's to enable.
            Request::Setup { .. } => Ok(Value::Null),
            request => runtime.call(request, deadline),
        }
    }
}

fn main() {
    vendetta_provision::run(&Boxes)
}
