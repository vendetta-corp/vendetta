//! `vendetta-guest`, root inside a VM (integrations/sandbox/guest): the guest
//! agent (`serve`), the seed's boot step (`seed`), a sandbox's start
//! (`sandbox`), a host's enrollment (`enroll`), and the image build's
//! `install guest|host`.

#[cfg(target_os = "linux")]
mod boot;
#[cfg(target_os = "linux")]
mod install;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("vendetta-guest runs inside a Linux VM only");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
use anyhow::{Result, bail};
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use vendetta_vm::{agent::Agent, guest::PORT};

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["serve"] => serve(),
        ["seed"] => boot::seed(),
        ["sandbox"] => boot::sandbox(),
        ["enroll"] => boot::enroll(),
        ["install", kind] => install::install(kind),
        _ => Err(anyhow::anyhow!(
            "usage: vendetta-guest serve | seed | sandbox | enroll | install guest|host"
        )),
    };
    if let Err(error) = result {
        eprintln!("vendetta-guest: {error:#}");
        std::process::exit(1);
    }
}

/// The agent, reading the seed's token and env for each connection: a seed
/// read late still lets the next one in.
#[cfg(target_os = "linux")]
fn serve() -> Result<()> {
    let listener = vendetta_vm::agent::listen_vsock(PORT)?;
    loop {
        let fd = unsafe {
            libc::accept4(
                std::os::fd::AsRawFd::as_raw_fd(&listener),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC,
            )
        };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EBADF) {
                bail!("accept: {error}");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            continue;
        }
        let stream = std::os::unix::net::UnixStream::from(unsafe {
            <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd)
        });
        vendetta_instance::spawn(move || {
            let agent = Arc::new(Agent {
                token: boot::token().unwrap_or_default(),
                env: boot::command_env(),
            });
            if let Err(error) = agent.handle(stream) {
                eprintln!("vendetta-guest: {error:#}");
            }
        });
    }
}
