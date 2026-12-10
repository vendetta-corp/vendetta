//! The state file's writes. Each is whole and renamed into place before it
//! returns, so a killed or panicking process loses none: only the page cache
//! holds it until synced. A durable write is synced before it returns, as an
//! effect another party keeps needs (`effects.rs`). A lazy one is synced by
//! this store's thread soon after, so a delivery never waits on an fsync a
//! busy disk holds for seconds: only where what the transport shows lives in
//! memory (`Capabilities::shows_from_memory`), and only the system going down
//! first loses it. A durable write first waits for the syncs before it.
use super::*;
use std::sync::{Condvar, Mutex};

pub(super) struct Disk {
    path: PathBuf,
    /// The state file's stamp as last written, by which a write refuses a
    /// file changed outside.
    stamp: Option<Stamp>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Default)]
struct Queue {
    /// Files written since their sync began.
    dirty: Vec<PathBuf>,
    syncing: bool,
    failed: Option<String>,
    closed: bool,
}

impl Disk {
    pub(super) fn new(path: PathBuf, stamp: Option<Stamp>) -> Self {
        Self {
            path,
            stamp,
            shared: Arc::new(Shared {
                queue: Mutex::new(Queue::default()),
                changed: Condvar::new(),
            }),
            thread: None,
        }
    }

    /// Writes `raw` to `target`, synced, after the syncs before it.
    pub(super) fn write_now(&mut self, target: &Path, raw: &[u8]) -> Result<()> {
        self.flush()?;
        self.write(target, raw, true)
    }

    /// Writes `raw` to `target` now; this store's thread syncs it.
    pub(super) fn write_later(&mut self, target: &Path, raw: &[u8]) -> Result<()> {
        if let Some(failed) = &self.shared.queue.lock().unwrap().failed {
            bail!("Messaging state could not be written: {failed}");
        }
        self.write(target, raw, false)?;
        if self.thread.is_none() {
            let shared = self.shared.clone();
            self.thread = Some(
                vendetta_instance::Builder::new()
                    .name("router-writes".into())
                    .spawn(move || shared.run())
                    .context("Cannot start the messaging state's writer")?,
            );
        }
        {
            let mut queue = self.shared.queue.lock().unwrap();
            if !queue.dirty.iter().any(|dirty| dirty == target) {
                queue.dirty.push(target.to_owned());
            }
        }
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Waits for the syncs so far: a failed one's error.
    pub(super) fn flush(&self) -> Result<()> {
        let mut queue = self.shared.queue.lock().unwrap();
        while !queue.dirty.is_empty() || queue.syncing {
            queue = self.shared.changed.wait(queue).unwrap();
        }
        if let Some(failed) = &queue.failed {
            bail!("Messaging state could not be written: {failed}");
        }
        Ok(())
    }

    fn write(&mut self, target: &Path, raw: &[u8], sync: bool) -> Result<()> {
        if let Some(stamp) = write_file(&self.path, &self.stamp, target, raw, sync)? {
            self.stamp = Some(stamp);
        }
        Ok(())
    }
}

impl Shared {
    fn run(&self) {
        let mut queue = self.queue.lock().unwrap();
        loop {
            if queue.dirty.is_empty() {
                if queue.closed {
                    return;
                }
                queue = self.changed.wait(queue).unwrap();
                continue;
            }
            let dirty = std::mem::take(&mut queue.dirty);
            queue.syncing = true;
            drop(queue);
            // A disk busy for seconds, in a test (`VENDETTA_TEST_SLOW_DISK_MS`).
            std::thread::sleep(crate::timer("SLOW_DISK", std::time::Duration::ZERO));
            let synced = sync(&dirty);
            queue = self.queue.lock().unwrap();
            queue.syncing = false;
            if let Err(error) = synced {
                let error = crate::diagnostic(&error);
                eprintln!("Messaging state could not be synced: {error}");
                queue.failed = Some(error);
            }
            self.changed.notify_all();
        }
    }
}

/// Syncs each file, then the folder that holds their renames.
fn sync(files: &[PathBuf]) -> Result<()> {
    for file in files {
        File::open(file)?.sync_all()?;
    }
    if let Some(folder) = files.first().and_then(|file| file.parent()) {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

impl Drop for Disk {
    /// What was written is synced before the store goes.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.queue.lock().unwrap().closed = true;
        self.shared.changed.notify_all();
        let _ = thread.join();
    }
}

/// Writes `raw` to `target` atomically, synced when `sync`, never over a
/// state file at `path` whose stamp is no longer `stamp`; the state file's
/// new stamp when `target` is it.
fn write_file(
    path: &Path,
    stamp: &Option<Stamp>,
    target: &Path,
    raw: &[u8],
    sync: bool,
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
        if sync {
            file.sync_all()?;
        }
        // A user repair arriving during serialization must also be preserved.
        ensure!(
            current()? == *stamp,
            "Messaging state changed externally; it was not overwritten"
        );
        fs::rename(&temporary, target)?;
        if sync {
            File::open(parent)?.sync_all()?;
        }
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
    fn a_lazy_write_is_in_place_at_once_and_synced_after() {
        let (_directory, state, cursors) = folder();
        let mut disk = Disk::new(state.clone(), None);
        // In place before it returns: a process killed now loses nothing.
        disk.write_later(&state, b"one").unwrap();
        disk.write_later(&cursors, b"c1").unwrap();
        disk.write_later(&cursors, b"c2").unwrap();
        assert_eq!(fs::read(&state).unwrap(), b"one");
        assert_eq!(fs::read(&cursors).unwrap(), b"c2");
        disk.flush().unwrap();
        // A durable write comes after the syncs before it.
        disk.write_later(&state, b"two").unwrap();
        disk.write_now(&state, b"three").unwrap();
        assert_eq!(fs::read(&state).unwrap(), b"three");
        disk.write_later(&state, b"four").unwrap();
        drop(disk);
        assert_eq!(fs::read(&state).unwrap(), b"four");
    }

    #[test]
    fn a_write_over_a_file_changed_outside_is_refused() {
        let (_directory, state, _) = folder();
        let mut disk = Disk::new(state.clone(), None);
        disk.write_now(&state, b"one").unwrap();
        // Changed outside: never overwritten, and said at the next write.
        fs::write(&state, b"repaired").unwrap();
        let error = disk.write_later(&state, b"two").unwrap_err().to_string();
        assert!(error.contains("changed externally"), "{error}");
        assert!(disk.write_later(&state, b"three").is_err());
        assert!(disk.write_now(&state, b"three").is_err());
        assert_eq!(fs::read(&state).unwrap(), b"repaired");
    }
}
