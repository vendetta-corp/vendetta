//! `vendetta-provision-vm`: sandboxes and hosts as a full VM under libvirt's session (QEMU/KVM)
//! (docs/dev/plans/vms.md). `call` and `host` answer the provisioner
//! contracts; `exec NAME …` is the argv every `exec_command` gives.

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("exec") {
        std::process::exit(vendetta_provision_vm::exec::main(&arguments[1..]));
    }
    vendetta_provision::run(&vendetta_provision_vm::Libvirt)
}
