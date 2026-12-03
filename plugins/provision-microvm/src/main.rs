//! `vendetta-provision-microvm`: sandboxes and hosts as Cloud Hypervisor micro
//! VMs (docs/dev/plans/vms.md). `call` and `host` answer the provisioner
//! contracts; `exec --dir DIR NAME …` is the argv every `exec_command` gives,
//! and `boot --dir DIR NAME` what each VM's unit runs.

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("exec") => std::process::exit(vendetta_provision_microvm::cli::exec(&arguments[1..])),
        Some("boot") => std::process::exit(vendetta_provision_microvm::cli::boot(&arguments[1..])),
        _ => vendetta_provision::run(&vendetta_provision_microvm::CloudHypervisor::default()),
    }
}
