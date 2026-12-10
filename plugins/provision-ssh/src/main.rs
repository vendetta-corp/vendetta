//! `vendetta-provision-ssh`: sandboxes on a host reached over SSH, in the host's
//! Docker or Podman, through the same CLI subset as on this host. The
//! host is a call's `settings` (`[hosts.NAME]`). A host that runs its
//! own Vendetta is attached to instead (`attached.rs`); the tests' fake
//! provisioner's host is driven over SSH as well (`fake.rs`, feature
//! `test-hooks`).

mod attached;
#[cfg(feature = "test-hooks")]
mod fake;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use vendetta_provision::{Call, Provisioner, Request};
use vendetta_provision_docker::{Kind, Runtime, ssh};

struct Hosts;

impl Provisioner for Hosts {
    fn call(&self, call: Call) -> Result<Value> {
        let settings: ssh::Settings = serde_json::from_value(
            call.settings
                .clone()
                .context("A host's call carries its settings")?,
        )
        .context("A host's settings")?;
        if settings.vendetta {
            let deadline = call.deadline();
            return attached::Attached::new(&settings)?.call(call.request, deadline);
        }
        #[cfg(feature = "test-hooks")]
        if settings.runtime == "fake" {
            return fake::call(&settings, call);
        }
        let kind = match settings.runtime.as_str() {
            "docker" => Kind::Docker,
            "podman" => Kind::Podman,
            other => bail!("A host runs docker or podman, not {other}"),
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
            // A host's restart unit is its own owner's to enable.
            Request::Setup { .. } => Ok(Value::Null),
            request => runtime.call(request, deadline),
        }
    }
}

fn main() {
    vendetta_provision::run(&Hosts)
}
