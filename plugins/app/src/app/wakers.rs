//! Wakes each connection's session when the hub has output for it: an event
//! for every device, or a reply for one. A session waits on its socket and its
//! waker together, so output goes out as soon as it is queued.
use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(crate) struct Wakers {
    sessions: Mutex<Vec<(u64, Arc<OwnedFd>)>>,
}

impl Wakers {
    /// A session's waker, readable once the hub has output.
    pub(crate) fn register(&self, connection: u64) -> std::io::Result<Arc<OwnedFd>> {
        // SAFETY: eventfd returns a new descriptor or -1.
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is a fresh descriptor this process owns.
        let fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        self.lock().push((connection, fd.clone()));
        Ok(fd)
    }

    pub(crate) fn remove(&self, connection: u64) {
        self.lock().retain(|(id, _)| *id != connection);
    }

    /// Wakes every session; each takes what is its own.
    pub(crate) fn wake(&self) {
        for (_, fd) in self.lock().iter() {
            let one = 1u64;
            // A full counter already wakes its session; nothing to retry.
            // SAFETY: writes 8 bytes from a live u64 to an eventfd this holds.
            unsafe { libc::write(fd.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(u64, Arc<OwnedFd>)>> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Clears a waker after its session woke.
pub(crate) fn drain(fd: &OwnedFd) {
    let mut count = 0u64;
    // SAFETY: reads 8 bytes into a live u64 from a non-blocking eventfd.
    unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
}
