//! `vendetta-provision-microvm`: sandboxes and hosts as a Cloud Hypervisor micro VM under a systemd user unit, networked by passt
//! (docs/dev/plans/vms.md). `call` and `host` answer the provisioner
//! contracts; `exec NAME …` is the argv every `exec_command` gives.

fn main() {
    vendetta_provision::run(&vendetta_provision_microvm::CloudHypervisor)
}
