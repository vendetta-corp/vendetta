//! `vendetta-provision-vm`: sandboxes and hosts as a full VM under libvirt's session (QEMU/KVM)
//! (docs/dev/plans/vms.md). `call` and `host` answer the provisioner
//! contracts; `exec NAME …` is the argv every `exec_command` gives.

fn main() {
    vendetta_provision::run(&vendetta_provision_vm::Libvirt)
}
