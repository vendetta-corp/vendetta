//! Whether VMs run here: `/dev/kvm` writable and the programs a VMM needs
//! found, with the first missing one named.

use std::path::Path;
use vendetta_provision::{VmSupport, find_on_path};

/// `programs` are looked for on `PATH` or, when absolute, at their path.
pub fn probe(programs: &[&str]) -> VmSupport {
    let kvm = Path::new("/dev/kvm");
    let writable = std::ffi::CString::new("/dev/kvm")
        .map(|path| unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK) } == 0)
        .unwrap_or(false);
    let reason = if !kvm.exists() {
        Some("no /dev/kvm".to_owned())
    } else if !writable {
        Some("/dev/kvm is not writable: join the kvm group".to_owned())
    } else {
        programs
            .iter()
            .find(|program| {
                let path = Path::new(program);
                if path.is_absolute() {
                    !path.exists()
                } else {
                    find_on_path(program).is_none()
                }
            })
            .map(|program| format!("{program} is not installed"))
    };
    VmSupport {
        available: reason.is_none(),
        reason,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_missing_program_is_named() {
        let support = super::probe(&["vendetta-no-such-vmm"]);
        assert!(!support.available);
        assert!(support.reason.is_some());
    }
}
