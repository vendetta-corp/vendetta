//! The state file's writes. A durable write reaches disk before it returns,
//! as an effect another party keeps needs (`effects.rs`). A lazy one is
//! queued for this store's writer thread and returns at once, so a delivery
//! never waits on an fsync a busy disk holds for seconds: only where what the
//! transport shows lives in memory (`Capabilities::shows_from_memory`), and a
//! newer write of a file replaces one still queued. Writes keep their order;
//! a durable write first waits for those queued before it.
use super::*;
use std::sync::{Condvar, Mutex};

pub(super) struct Disk {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Shared {
    /// The state file, by whose stamp a write refuses a file changed outside.
    path: PathBuf,
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    stamp: Option<Stamp>,
    pending: Vec<Pending>,
    writing: bool,
    failed: Option<String>,
    closed: bool,
}

struct Pending {
    target: PathBuf,
    raw: Vec<u8>,
}

impl Disk {
    pub(super) fn new(path: PathBuf, stamp: Option<Stamp>) -> Self {
        Self {
            shared: Arc::new(Shared {
                path,
                queue: Mutex::new(Queue {
                    stamp,
                    ..Queue::default()
                }),
                changed: Condvar::new(),
            }),
            thread: None,
        }
    }

    /// Writes `raw` to `target` now, after the writes queued before it.
    pub(super) fn write_now(&mut self, target: &Path, raw: &[u8]) -> Result<()> {
        let mut queue = self.idle()?;
        let written = write_file(&self.shared.path, &queue.stamp, target, raw);
        match written {
            Ok(stamp) => {
                if stamp.is_some() {
                    queue.stamp = stamp;
                }
                Ok(())
            }
            Err(error) => {
                queue.failed = Some(crate::diagnostic(&error));
                Err(error)
            }
        }
    }

    /// Queues `raw` for `target` on the writer thread. The whole state file
    /// replaces every write still queued; a cursors file, its own.
    pub(super) fn write_later(&mut self, target: &Path, raw: Vec<u8>) -> Result<()> {
        {
            let mut queue = self.shared.queue.lock().unwrap();
            if let Some(failed) = &queue.failed {
                bail!("Messaging state could not be written: {failed}");
            }
            if target == self.shared.path {
                queue.pending.clear();
            } else {
                queue.pending.retain(|write| write.target != target);
            }
            queue.pending.push(Pending {
                target: target.to_owned(),
                raw,
            });
        }
        self.shared.changed.notify_all();
        if self.thread.is_none() {
            let shared = self.shared.clone();
            self.thread = Some(
                std::thread::Builder::new()
                    .name("router-writes".into())
                    .spawn(move || shared.run())
                    .context("Cannot start the messaging state's writer")?,
            );
        }
        Ok(())
    }

    /// Waits for the writes queued so far.
    pub(super) fn flush(&self) -> Result<()> {
        self.idle().map(drop)
    }

    /// The queue once nothing is queued or being written: a failed write's error.
    fn idle(&self) -> Result<std::sync::MutexGuard<'_, Queue>> {
        let mut queue = self.shared.queue.lock().unwrap();
        while !queue.pending.is_empty() || queue.writing {
            queue = self.shared.changed.wait(queue).unwrap();
        }
        if let Some(failed) = &queue.failed {
            bail!("Messaging state could not be written: {failed}");
        }
        Ok(queue)
    }
}

impl Shared {
    fn run(&self) {
        let mut queue = self.queue.lock().unwrap();
        loop {
            if queue.pending.is_empty() {
                if queue.closed {
                    return;
                }
                queue = self.changed.wait(queue).unwrap();
                continue;
            }
            let write = queue.pending.remove(0);
            queue.writing = true;
            let stamp = queue.stamp.clone();
            drop(queue);
            let written = write_file(&self.path, &stamp, &write.target, &write.raw);
            queue = self.queue.lock().unwrap();
            queue.writing = false;
            match written {
                Ok(Some(stamp)) => queue.stamp = Some(stamp),
                Ok(None) => {}
                Err(error) => {
                    let error = crate::diagnostic(&error);
                    eprintln!("Messaging state could not be written: {error}");
                    queue.failed = Some(error);
                    queue.pending.clear();
                }
            }
            self.changed.notify_all();
        }
    }
}

impl Drop for Disk {
    /// What is queued reaches disk before the store goes.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.queue.lock().unwrap().closed = true;
        self.shared.changed.notify_all();
        let _ = thread.join();
    }
}

/// Writes `raw` to `target` atomically, never over a state file at `path`
/// whose stamp is no longer `stamp`; the state file's new stamp when
/// `target` is it.
fn write_file(
    path: &Path,
    stamp: &Option<Stamp>,
    target: &Path,
    raw: &[u8],
) -> Result<Option<Stamp>> {
    let parent = path
        .parent()
        .context("Messaging state has no parent directory")?;
    private_directory(parent)?;
    let current = || -> Result<Option<Stamp>> {
        private_file(path)?
            .map(|file| file.metadata().map(|meta| Stamp::from(&meta)))
            .transpose()
            .map_err(Into::into)
    };
    ensure!(
        current()? == *stamp,
        "Messaging state changed externally; it was not overwritten"
    );
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let temporary = parent.join(format!(
        ".messaging-{}-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos(),
        NONCE.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(raw)?;
        file.sync_all()?;
        // A user repair arriving during serialization must also be preserved.
        ensure!(
            current()? == *stamp,
            "Messaging state changed externally; it was not overwritten"
        );
        fs::rename(&temporary, target)?;
        File::open(parent)?.sync_all()?;
        Ok(Stamp::from(&fs::symlink_metadata(path)?))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    let stamp = result?;
    Ok((target == path).then_some(stamp))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn folder() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let state = directory.path().join("state.json");
        let cursors = directory.path().join("state.json.cursors");
        (directory, state, cursors)
    }

    #[test]
    fn queued_writes_keep_their_order_and_the_newest_of_a_file_wins() {
        let (_directory, state, cursors) = folder();
        let mut disk = Disk::new(state.clone(), None);
        disk.write_later(&state, b"one".to_vec()).unwrap();
        disk.write_later(&cursors, b"c1".to_vec()).unwrap();
        disk.write_later(&cursors, b"c2".to_vec()).unwrap();
        disk.flush().unwrap();
        assert_eq!(fs::read(&state).unwrap(), b"one");
        assert_eq!(fs::read(&cursors).unwrap(), b"c2");
        // A durable write comes after those queued before it.
        disk.write_later(&state, b"two".to_vec()).unwrap();
        disk.write_now(&state, b"three").unwrap();
        assert_eq!(fs::read(&state).unwrap(), b"three");
        // What is queued reaches disk once the store goes.
        disk.write_later(&state, b"four".to_vec()).unwrap();
        drop(disk);
        assert_eq!(fs::read(&state).unwrap(), b"four");
    }

    #[test]
    fn a_queued_write_refused_fails_the_next_write() {
        let (_directory, state, _) = folder();
        let mut disk = Disk::new(state.clone(), None);
        disk.write_now(&state, b"one").unwrap();
        // Changed outside: never overwritten, and said at the next write.
        fs::write(&state, b"repaired").unwrap();
        disk.write_later(&state, b"two".to_vec()).unwrap();
        let error = disk.flush().unwrap_err().to_string();
        assert!(error.contains("changed externally"), "{error}");
        assert!(disk.write_later(&state, b"three".to_vec()).is_err());
        assert!(disk.write_now(&state, b"three").is_err());
        assert_eq!(fs::read(&state).unwrap(), b"repaired");
    }
}
