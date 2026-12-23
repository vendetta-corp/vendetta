//! A VM's network: passt in vhost-user mode, the guest's connections leaving
//! from this host's sockets. Unless told not to, passt takes connections to
//! the guest's gateway to this host's loopback; no VM gets that, and only a
//! host whose coordinator listens there gets [`HOST_LOOPBACK`] taken to it.

use std::{ffi::OsString, path::Path};
use vendetta_provision::host::HOST_LOOPBACK;

/// passt's arguments, serving `socket`. `host_loopback`: [`HOST_LOOPBACK`]
/// reaches this host's loopback (a host joining a coordinator listening there).
pub fn passt_args(socket: &Path, host_loopback: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--vhost-user", "--foreground", "--quiet", "--no-map-gw"]
        .into_iter()
        .map(OsString::from)
        .collect();
    if host_loopback {
        args.push("--map-host-loopback".into());
        args.push(HOST_LOOPBACK.to_string().into());
    }
    args.push("--socket".into());
    args.push(socket.into());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_host_reaching_its_coordinator_has_an_address_for_this_hosts_loopback() {
        let args = |host_loopback| {
            passt_args(Path::new("/run/passt.sock"), host_loopback)
                .into_iter()
                .map(|arg| arg.into_string().unwrap())
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(
            args(false),
            "--vhost-user --foreground --quiet --no-map-gw --socket /run/passt.sock"
        );
        assert_eq!(
            args(true),
            "--vhost-user --foreground --quiet --no-map-gw --map-host-loopback 169.254.86.1 --socket /run/passt.sock"
        );
    }
}
