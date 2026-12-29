//! Wakes each connection's session when the hub has output for it: an event
//! for every device, or a reply for one. A session waits on its socket and its
//! waker together, so output goes out as soon as it is queued.
use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
};

/// Each session's waker: the end its session waits on, and the end written to
/// wake it (one eventfd on Linux, a pipe's two ends elsewhere).
type Waker = (u64, Arc<OwnedFd>, Arc<OwnedFd>);

#[derive(Default)]
pub(crate) struct Wakers {
    sessions: Mutex<Vec<Waker>>,
}

impl Wakers {
    /// A session's waker, readable once the hub has output.
    pub(crate) fn register(&self, connection: u64) -> std::io::Result<Arc<OwnedFd>> {
        let (read, write) = waker()?;
        self.lock().push((connection, read.clone(), write));
        Ok(read)
    }

    pub(crate) fn remove(&self, connection: u64) {
        self.lock().retain(|(id, _, _)| *id != connection);
    }

    /// Wakes every session; each takes what is its own.
    pub(crate) fn wake(&self) {
        self.wake_if(|_| true);
    }

    /// Wakes the sessions of the connections `is_it` names.
    pub(crate) fn wake_if(&self, is_it: impl Fn(u64) -> bool) {
        for (_, _, fd) in self.lock().iter().filter(|(id, _, _)| is_it(*id)) {
            let one = 1u64;
            // A full counter or pipe already wakes its session; nothing to retry.
            // SAFETY: writes 8 bytes from a live u64 to a waker this holds.
            unsafe { libc::write(fd.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Waker>> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A new waker's two ends, non-blocking: one eventfd for both on Linux.
#[cfg(target_os = "linux")]
fn waker() -> std::io::Result<(Arc<OwnedFd>, Arc<OwnedFd>)> {
    // SAFETY: eventfd returns a new descriptor or -1.
    let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` is a fresh descriptor this process owns.
    let fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
    Ok((fd.clone(), fd))
}

/// A new waker's two ends, non-blocking: a pipe where there is no eventfd.
#[cfg(not(target_os = "linux"))]
fn waker() -> std::io::Result<(Arc<OwnedFd>, Arc<OwnedFd>)> {
    let mut fds = [0; 2];
    // SAFETY: pipe fills two new descriptors or returns -1.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both are fresh descriptors this process owns.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    for fd in [&read, &write] {
        // SAFETY: fcntl on a descriptor this holds.
        let ok = unsafe {
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) == 0
                && libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) == 0
        };
        if !ok {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok((Arc::new(read), Arc::new(write)))
}

/// Clears a waker after its session woke: all it holds, without blocking.
pub(crate) fn drain(fd: &OwnedFd) {
    let mut buffer = [0u8; 64];
    // SAFETY: reads into a live buffer from a non-blocking waker.
    while unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
}
