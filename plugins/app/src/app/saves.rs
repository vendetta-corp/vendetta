//! The hub's saves of its chats' file. A save writes and renames the file at
//! once, which only the page cache holds until synced, and a thread of its own
//! syncs it: no device, delivery, or state change waits on an fsync a busy disk
//! holds for seconds, and a killed or panicking plugin loses nothing. Only the
//! system going down first loses the last moment's names, pins, and read
//! marks; a planned stop syncs them before it exits.
use anyhow::Result;
use std::fs::File;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub(crate) struct Saves {
    shared: Arc<Shared>,
    thread: OnceLock<std::thread::JoinHandle<()>>,
}

struct Shared {
    file: PathBuf,
    slot: Mutex<Slot>,
    changed: Condvar,
}

#[derive(Default)]
struct Slot {
    /// Written since the last sync began.
    dirty: bool,
    syncing: bool,
    closed: bool,
}

impl Saves {
    pub(crate) fn new(file: PathBuf) -> Self {
        Self {
            shared: Arc::new(Shared {
                file,
                slot: Mutex::new(Slot::default()),
                changed: Condvar::new(),
            }),
            thread: OnceLock::new(),
        }
    }

    /// Replaces the file with `raw` now; it is synced soon after.
    pub(crate) fn save(&self, raw: &[u8]) -> Result<()> {
        let folder = self
            .shared
            .file
            .parent()
            .ok_or_else(|| anyhow::anyhow!("The app's chats file has no folder"))?;
        vendetta_protocol::write_atomic(
            &folder.join(".app-topics.tmp"),
            &self.shared.file,
            raw,
            vendetta_protocol::Atomic::UNSYNCED,
        )?;
        if self.thread.get().is_none() {
            let shared = self.shared.clone();
            let thread = std::thread::Builder::new()
                .name("app-saves".into())
                .spawn(move || shared.run())?;
            let _ = self.thread.set(thread);
        }
        self.shared.slot.lock().unwrap().dirty = true;
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Waits until what was saved so far is synced.
    #[cfg(test)]
    pub(crate) fn flush(&self) {
        self.shared.flush();
    }

    /// What waits for the syncs without holding the hub.
    pub(crate) fn synced(&self) -> Synced {
        Synced(self.shared.clone())
    }
}

/// Waits for the hub's saves to be synced, the hub's lock not held.
pub(crate) struct Synced(Arc<Shared>);

impl Synced {
    pub(crate) fn wait(&self) {
        self.0.flush();
    }
}

impl Shared {
    fn flush(&self) {
        let mut slot = self.slot.lock().unwrap();
        while slot.dirty || slot.syncing {
            slot = self.changed.wait(slot).unwrap();
        }
    }

    fn run(&self) {
        let mut slot = self.slot.lock().unwrap();
        loop {
            if !slot.dirty {
                if slot.closed {
                    return;
                }
                slot = self.changed.wait(slot).unwrap();
                continue;
            }
            slot.dirty = false;
            slot.syncing = true;
            drop(slot);
            // A disk busy for seconds, in a test (`VENDETTA_TEST_SLOW_DISK_MS`).
            std::thread::sleep(vendetta_chat_router::timer(
                "SLOW_DISK",
                std::time::Duration::ZERO,
            ));
            if let Err(error) = self.sync() {
                eprintln!("The app's chats could not be synced: {error:#}");
            }
            slot = self.slot.lock().unwrap();
            slot.syncing = false;
            self.changed.notify_all();
        }
    }

    /// Syncs the file and the rename that put it there.
    fn sync(&self) -> Result<()> {
        File::open(&self.file)?.sync_all()?;
        if let Some(folder) = self.file.parent() {
            File::open(folder)?.sync_all()?;
        }
        Ok(())
    }
}

impl Drop for Saves {
    /// What was saved is synced before the hub goes.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.slot.lock().unwrap().closed = true;
        self.shared.changed.notify_all();
        let _ = thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_is_in_place_at_once_and_synced_after() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("app-topics.json");
        let saves = Saves::new(file.clone());
        // In place before it returns: a plugin killed now loses nothing.
        saves.save(b"one").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"one");
        saves.save(b"two").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        saves.flush();
        let slot = saves.shared.slot.lock().unwrap();
        assert!(!slot.dirty && !slot.syncing);
        drop(slot);
        saves.save(b"three").unwrap();
        drop(saves);
        assert_eq!(std::fs::read(&file).unwrap(), b"three");
        // No temporary is left beside it.
        let names: Vec<_> = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("app-topics.json")]);
    }
}
