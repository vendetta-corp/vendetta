//! The hub's saves of its chats' file, on a thread of their own: a save
//! serializes under the hub's lock and returns, and the writer keeps only the
//! newest, so no device, delivery, or state change waits on an fsync a busy
//! disk holds for seconds. What a crash loses is the last moment's names,
//! pins, and read marks, which the router and devices give again.
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Weak};

/// Each file's live writer, so a hub opening it reads what is queued.
static WRITERS: Mutex<Option<HashMap<PathBuf, Weak<Shared>>>> = Mutex::new(None);

pub(crate) struct Saves {
    shared: Arc<Shared>,
    thread: std::sync::OnceLock<std::thread::JoinHandle<()>>,
}

struct Shared {
    file: PathBuf,
    slot: Mutex<Slot>,
    changed: Condvar,
}

#[derive(Default)]
struct Slot {
    next: Option<Vec<u8>>,
    writing: bool,
    closed: bool,
}

impl Saves {
    pub(crate) fn new(file: PathBuf) -> Self {
        let shared = Arc::new(Shared {
            file: file.clone(),
            slot: Mutex::new(Slot::default()),
            changed: Condvar::new(),
        });
        let mut writers = WRITERS.lock().unwrap();
        let writers = writers.get_or_insert_with(HashMap::new);
        writers.retain(|_, writer| writer.strong_count() > 0);
        writers.insert(file, Arc::downgrade(&shared));
        Self {
            shared,
            thread: std::sync::OnceLock::new(),
        }
    }

    /// Waits for what a live writer of `file` has queued: before reading it.
    pub(crate) fn settle(file: &std::path::Path) {
        let writer = WRITERS
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|writers| writers.get(file)?.upgrade());
        if let Some(writer) = writer {
            writer.flush();
        }
    }

    /// Queues `raw` as the file's next contents, replacing any not yet written.
    pub(crate) fn save(&self, raw: Vec<u8>) -> Result<()> {
        if self.thread.get().is_none() {
            let shared = self.shared.clone();
            let thread = std::thread::Builder::new()
                .name("app-saves".into())
                .spawn(move || shared.run())?;
            let _ = self.thread.set(thread);
        }
        self.shared.slot.lock().unwrap().next = Some(raw);
        self.shared.changed.notify_all();
        Ok(())
    }

    /// Waits for the saves queued so far.
    #[cfg(test)]
    pub(crate) fn flush(&self) {
        self.shared.flush();
    }
}

impl Shared {
    fn flush(&self) {
        let mut slot = self.slot.lock().unwrap();
        while slot.next.is_some() || slot.writing {
            slot = self.changed.wait(slot).unwrap();
        }
    }

    fn run(&self) {
        let mut slot = self.slot.lock().unwrap();
        loop {
            let Some(raw) = slot.next.take() else {
                if slot.closed {
                    return;
                }
                slot = self.changed.wait(slot).unwrap();
                continue;
            };
            slot.writing = true;
            drop(slot);
            if let Err(error) = self.write(&raw) {
                eprintln!("The app's chats could not be saved: {error:#}");
            }
            slot = self.slot.lock().unwrap();
            slot.writing = false;
            self.changed.notify_all();
        }
    }

    fn write(&self, raw: &[u8]) -> Result<()> {
        let folder = self
            .file
            .parent()
            .ok_or_else(|| anyhow::anyhow!("The app's chats file has no folder"))?;
        let temporary = folder.join(format!(".app-topics-{}.tmp", std::process::id()));
        vendetta_protocol::write_atomic(
            &temporary,
            &self.file,
            raw,
            vendetta_protocol::Atomic::PRIVATE,
        )
    }
}

impl Drop for Saves {
    /// What is queued reaches disk before the hub goes.
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.slot.lock().unwrap().closed = true;
        self.shared.changed.notify_all();
        let _ = thread.join();
    }
}
