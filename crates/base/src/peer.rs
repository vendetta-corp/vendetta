//! Work on behalf of a peer on a Unix socket that stops once the peer hangs up.

use std::{
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

/// Run `work` with a stop that also fires once the peer hangs up, so a long
/// call ends with its caller instead of running on for no one.
pub fn while_connected<T>(
    peer: &UnixStream,
    stop: &AtomicBool,
    work: impl FnOnce(&AtomicBool) -> T,
) -> T {
    use std::os::fd::AsRawFd;
    let ended = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let watcher = vendetta_instance::scoped(scope, || {
            let mut byte = 0u8;
            while !done.load(Ordering::Acquire) {
                // Peeking leaves any next request unread; zero is the peer's end.
                let read = unsafe {
                    libc::recv(
                        peer.as_raw_fd(),
                        (&raw mut byte).cast(),
                        1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    )
                };
                if read == 0 || stop.load(Ordering::Acquire) {
                    ended.store(true, Ordering::Release);
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        let result = work(&ended);
        done.store(true, Ordering::Release);
        let _ = watcher.join();
        result
    })
}
