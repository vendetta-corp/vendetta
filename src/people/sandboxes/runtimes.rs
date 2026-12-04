//! `sandbox_runtimes`: the provisioners a new sandbox project can take
//! here, for New Sandbox Project's choice: the container runtime first,
//! then each VM runtime, with why one cannot run here.

use super::{NO_RUNTIME, VM_RUNTIMES, cli::container_runtime, provisioner::Runtime};
use anyhow::Result;
use vendetta_protocol::rpc::hosts::{SandboxRuntime, SandboxRuntimeList};

pub fn list() -> Result<SandboxRuntimeList> {
    let settings =
        super::settings(crate::agents::master_start::config_path().map(ToOwned::to_owned))?;
    Ok(listed(&settings, |name| {
        Runtime::named(&settings, name).and_then(|runtime| runtime.describe())
    }))
}

/// The runtimes as `describe` answers for each; a person's sandboxes run
/// in the admin's Podman only.
pub(super) fn listed(
    settings: &super::Settings,
    describe: impl Fn(&str) -> Result<vendetta_provision::Description>,
) -> SandboxRuntimeList {
    let person = crate::people::person::is_person();
    let container = if person {
        super::provisioner::PEOPLE.to_owned()
    } else {
        container_runtime(settings)
    };
    let mut names = vec![container];
    if !person {
        names.extend(VM_RUNTIMES.map(str::to_owned));
    }
    let runtimes = names
        .into_iter()
        .map(|name| {
            let vm = super::is_vm(&name);
            let (available, reason) = match describe(&name) {
                Ok(description) => match description.vm {
                    Some(support) => (support.available, support.reason),
                    None => (true, None),
                },
                Err(error) => (false, Some(format!("{error:#}"))),
            };
            SandboxRuntime {
                kind: if vm { name.clone() } else { "container".into() },
                default: settings.runtime != NO_RUNTIME
                    && (name == settings.runtime || (person && !vm)),
                defaults: vm.then(|| crate::hosts::vms::defaults(&settings.vms)),
                runtime: name,
                available,
                reason,
            }
        })
        .collect();
    SandboxRuntimeList {
        runtimes,
        budget: if person {
            Default::default()
        } else {
            crate::hosts::vms::budget(&settings.vms)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn the_container_runtime_comes_first_and_vms_say_why_not() {
        let settings = super::super::Settings {
            runtime: "podman".into(),
            ..Default::default()
        };
        let found = listed(&settings, |name| match name {
            "podman" => Ok(Default::default()),
            "vm" => Ok(vendetta_provision::Description {
                no_binds: true,
                vm: Some(vendetta_provision::VmSupport {
                    available: false,
                    reason: Some("No /dev/kvm".into()),
                }),
                ..Default::default()
            }),
            _ => bail!("No provisioner microvm: vendetta-provision-microvm is not installed"),
        });
        let names: Vec<(&str, &str, bool, bool)> = found
            .runtimes
            .iter()
            .map(|runtime| {
                (
                    runtime.runtime.as_str(),
                    runtime.kind.as_str(),
                    runtime.available,
                    runtime.default,
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("podman", "container", true, true),
                ("vm", "vm", false, false),
                ("microvm", "microvm", false, false)
            ]
        );
        assert_eq!(found.runtimes[1].reason.as_deref(), Some("No /dev/kvm"));
        assert!(
            found.runtimes[2]
                .reason
                .as_deref()
                .unwrap()
                .contains("not installed")
        );
        assert_eq!(found.runtimes[1].defaults.as_ref().unwrap().cpus, Some(2));
        assert!(found.runtimes[0].defaults.is_none());
        // With a VM runtime the default, the container one is [vms] images.
        let settings = super::super::Settings {
            runtime: "vm".into(),
            ..Default::default()
        };
        let found = listed(&settings, |_| Ok(Default::default()));
        assert_eq!(found.runtimes[0].runtime, "podman");
        assert!(!found.runtimes[0].default && found.runtimes[1].default);
    }
}
