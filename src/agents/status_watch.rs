//! Whether an agent's status record said something new since a read last
//! asked: inotify on the records' folder, drained by the read itself, so a
//! record written before a read is one it sees. A rewrite that changes only
//! a helper's heartbeat says nothing new.

use std::{
    collections::HashMap,
    ffi::OsString,
    hash::{Hash, Hasher},
    os::unix::ffi::{OsStrExt, OsStringExt},
    sync::Mutex,
};

struct Watch {
    fd: i32,
    /// What each record last said, by file name.
    said: HashMap<OsString, u64>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the descriptor is this watch's own, closed once.
        unsafe { libc::close(self.fd) };
    }
}

/// Opened by the first read that asks; `Some(None)` where inotify serves none.
static WATCH: Mutex<Option<Option<Watch>>> = Mutex::new(None);

const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_MOVED_TO
    | libc::IN_MOVED_FROM
    | libc::IN_DELETE
    | libc::IN_ONLYDIR;

/// Whether a status record may have said something new since the last ask:
/// always where the folder cannot be watched.
pub(crate) fn changed() -> bool {
    // Unit tests share no state folder; the integration tests watch theirs.
    if cfg!(test) {
        return false;
    }
    let mut held = WATCH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let watch = held.get_or_insert_with(open);
    let Some(watch) = watch.as_mut() else {
        return true;
    };
    let mut names = Vec::new();
    let mut overflowed = false;
    let mut buffer = [0u8; 16 * 1024];
    loop {
        // SAFETY: the buffer is ours and its length is passed.
        let read = unsafe { libc::read(watch.fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        let Ok(read) = usize::try_from(read) else {
            // EAGAIN: nothing more queued. Anything else: read afresh.
            overflowed |= std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock;
            break;
        };
        if read == 0 {
            break;
        }
        let header = std::mem::size_of::<libc::inotify_event>();
        let mut offset = 0;
        while offset + header <= read {
            // SAFETY: the kernel wrote whole events into the bytes read.
            let event = unsafe {
                std::ptr::read_unaligned(buffer[offset..].as_ptr().cast::<libc::inotify_event>())
            };
            let start = offset + header;
            let end = (start + event.len as usize).min(read);
            overflowed |= event.mask & libc::IN_Q_OVERFLOW != 0;
            let name: Vec<u8> = buffer[start..end]
                .iter()
                .copied()
                .take_while(|byte| *byte != 0)
                .collect();
            if name.ends_with(b".json") {
                names.push(OsString::from_vec(name));
            }
            offset = end;
        }
    }
    let directory = crate::agents::hooks::directory();
    let mut changed = overflowed;
    names.sort();
    names.dedup();
    for name in names {
        let now = said(&directory.join(&name));
        let before = match now {
            Some(now) => watch.said.insert(name, now),
            None => watch.said.remove(&name),
        };
        changed |= now != before;
    }
    changed
}

fn open() -> Option<Watch> {
    // SAFETY: inotify_init1 takes flags only.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let watch = Watch {
        fd,
        said: HashMap::new(),
    };
    let directory = crate::agents::hooks::directory();
    let path = std::ffi::CString::new(directory.as_os_str().as_bytes()).ok()?;
    // SAFETY: a valid descriptor and a NUL-terminated path.
    (unsafe { libc::inotify_add_watch(fd, path.as_ptr(), MASK) } >= 0).then_some(watch)
}

/// What a status record says that a listing shows, hashed; `None` for a
/// file that is not one, or is gone.
fn said(path: &std::path::Path) -> Option<u64> {
    let raw = std::fs::read(path).ok()?;
    let record = serde_json::from_slice::<vendetta_harness::status::HookRecord>(&raw).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (
        record.state,
        record.question_pending,
        record.session_id,
        record.detail,
        record.updated_ms,
    )
        .hash(&mut hasher);
    Some(hasher.finish())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_heartbeat_says_nothing_new_a_state_does() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("1.json");
        let record = |state: &str, heartbeat: u64| {
            format!(
                r#"{{"pid":1,"process_start":"2","provider":"claude","session_id":"s","state":"{state}","detail":"","updated_ms":5,"heartbeat_ms":{heartbeat}}}"#
            )
        };
        std::fs::write(&path, record("idle", 1)).unwrap();
        let first = super::said(&path);
        assert!(first.is_some());
        std::fs::write(&path, record("idle", 2)).unwrap();
        assert_eq!(super::said(&path), first);
        std::fs::write(&path, record("running", 2)).unwrap();
        assert_ne!(super::said(&path), first);
        std::fs::write(&path, "{}").unwrap();
        assert_eq!(super::said(&path), None);
    }
}
