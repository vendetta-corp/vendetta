//! A worker's side of the library: the coordinator's manifest as it last
//! said it, and each skill it lists in the verified store, fetched by hash.
//! With no coordinator the worker's own plugin is the library and reads it
//! directly. The last manifest stays while the coordinator is away.
use super::Service;
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    collections::BTreeSet,
    io::{BufReader, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use vendetta_library::{entries::Manifest, store::Store, wire};

enum Sink {
    Local(Arc<Service>),
    Remote(PathBuf),
}

/// What the worker holds of the library now.
#[derive(Clone, Debug, Default)]
pub struct Held {
    pub manifest: Option<Manifest>,
    /// The coordinator answered last time it was asked.
    pub connected: bool,
    /// Hashes of the manifest's skills that are in the store.
    pub present: BTreeSet<String>,
}

pub struct Consumer {
    pub store: Arc<Store>,
    /// Where a live skill's changes go: this plugin's own library, or the coordinator's.
    sink: Sink,
    held: Arc<Mutex<Held>>,
    stop: Arc<AtomicBool>,
}

/// How long the coordinator may stay silent: it says it is alive more often.
const SILENT: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(5);

/// The socket a worker's plugin reaches the coordinator's through.
pub fn socket(state: &Path) -> PathBuf {
    state.join("coordinator/tools.sock")
}

/// A connection to the coordinator's plugin: through the worker's socket,
/// naming it first.
pub fn connect(socket: &Path) -> Result<UnixStream> {
    let mut stream = UnixStream::connect(socket).context("The coordinator is not reachable")?;
    stream.set_read_timeout(Some(SILENT))?;
    stream.set_write_timeout(Some(SILENT))?;
    stream.write_all(b"{\"to\":\"coordinator\"}\n")?;
    Ok(stream)
}

impl Consumer {
    pub fn snapshot(&self) -> Held {
        self.held.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// The library this plugin keeps itself, read directly.
    pub fn local(service: Arc<Service>) -> Self {
        let store = service.store.clone();
        let sink = service.clone();
        let held = Arc::new(Mutex::new(Held::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_held, thread_stop) = (held.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut seen = u64::MAX;
            while !thread_stop.load(Ordering::Acquire) {
                let tick = service.tick();
                if tick != seen || seen == u64::MAX {
                    seen = tick;
                    let manifest = service.manifest();
                    let present = manifest.skills.iter().map(|s| s.hash.clone()).collect();
                    *thread_held.lock().unwrap() = Held {
                        manifest: Some(manifest),
                        connected: true,
                        present,
                    };
                }
                service.wait_change(seen, Duration::from_millis(500));
            }
        });
        Self {
            store,
            sink: Sink::Local(sink),
            held,
            stop,
        }
    }

    /// The coordinator's library, through `socket`, kept in `store`.
    pub fn remote(socket: PathBuf, store: Arc<Store>, kept: PathBuf) -> Self {
        // The last manifest heard stays across a restart.
        let last: Option<Manifest> = std::fs::read(&kept)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok());
        let present = last
            .iter()
            .flat_map(|manifest| manifest.skills.iter())
            .filter(|skill| store.has(&skill.hash))
            .map(|skill| skill.hash.clone())
            .collect();
        let held = Arc::new(Mutex::new(Held {
            manifest: last,
            connected: false,
            present,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_held, thread_stop) = (held.clone(), stop.clone());
        let thread_store = store.clone();
        let sink = Sink::Remote(socket.clone());
        // A skill that failed to arrive is asked for again.
        let (retry_held, retry_stop, retry_store, retry_socket) =
            (held.clone(), stop.clone(), store.clone(), socket.clone());
        std::thread::spawn(move || {
            while !ends(&retry_stop) {
                sleep_unless(&retry_stop, RETRY);
                refetch(&retry_socket, &retry_store, &retry_held);
            }
        });
        std::thread::spawn(move || {
            while !ends(&thread_stop) {
                if let Err(error) =
                    follow(&socket, &thread_store, &thread_held, &thread_stop, &kept)
                {
                    thread_held.lock().unwrap().connected = false;
                    crate::listen::quiet_error("library", &error);
                }
                sleep_unless(&thread_stop, RETRY);
            }
        });
        Self {
            store,
            sink,
            held,
            stop,
        }
    }

    /// Sends a live skill's files to the library that holds it.
    pub fn put_live(&self, name: &str, files: &[vendetta_library::File]) -> Result<()> {
        match &self.sink {
            Sink::Local(service) => service.put_live("local", name, files),
            Sink::Remote(socket) => {
                let stream = connect(socket)?;
                wire::call(stream, &json!({"op": "put_live", "name": name}), files).map(drop)
            }
        }
    }
}

/// `stop`, or the process being asked to end, after which no wait lasts.
fn ends(stop: &AtomicBool) -> bool {
    stop.load(Ordering::Acquire) || vendetta_protocol_rt::terminating()
}

fn sleep_unless(stop: &AtomicBool, wait: Duration) {
    if !stop.load(Ordering::Acquire) {
        vendetta_protocol_rt::rest(wait);
    }
}

/// Reads manifests from one connection until it ends.
fn follow(
    socket: &Path,
    store: &Store,
    held: &Mutex<Held>,
    stop: &AtomicBool,
    kept: &Path,
) -> Result<()> {
    let stream = connect(socket)?;
    let mut reader = BufReader::new(stream);
    wire::write_frame(reader.get_mut(), &json!({"manifest": true}), &[])?;
    while !stop.load(Ordering::Acquire) {
        let (line, _) = wire::read_frame(&mut reader)?;
        wire::failed(&line)?;
        let Some(manifest) = line.get("manifest") else {
            held.lock().unwrap().connected = true;
            continue;
        };
        let manifest: Manifest = serde_json::from_value(manifest.clone())?;
        let present = fetch_missing(socket, store, &manifest);
        // The copies a manifest no longer lists go, once it is the one held.
        let keep: BTreeSet<String> = manifest.skills.iter().map(|s| s.hash.clone()).collect();
        store.keep_only(&keep);
        vendetta_protocol_rt::write_private(kept, &serde_json::to_vec(&manifest)?)?;
        *held.lock().unwrap() = Held {
            manifest: Some(manifest),
            connected: true,
            present,
        };
    }
    Ok(())
}

/// Fetches what the held manifest lists and the store still lacks.
fn refetch(socket: &Path, store: &Store, held: &Mutex<Held>) {
    let manifest = {
        let held = held.lock().unwrap();
        match &held.manifest {
            Some(manifest)
                if manifest
                    .skills
                    .iter()
                    .any(|s| !held.present.contains(&s.hash)) =>
            {
                manifest.clone()
            }
            _ => return,
        }
    };
    let present = fetch_missing(socket, store, &manifest);
    let mut held = held.lock().unwrap();
    // Only while it is still the manifest that was fetched for.
    if held.manifest.as_ref() == Some(&manifest) {
        held.present = present;
    }
}

/// Fetches each listed skill the store lacks, each checked against its hash.
/// Returns the hashes now in the store.
fn fetch_missing(socket: &Path, store: &Store, manifest: &Manifest) -> BTreeSet<String> {
    let mut present = BTreeSet::new();
    for skill in &manifest.skills {
        if store.has(&skill.hash) {
            present.insert(skill.hash.clone());
            continue;
        }
        let fetched = connect(socket)
            .and_then(|stream| wire::call(stream, &json!({"skill": skill.hash}), &[]))
            .and_then(|(_, files)| store.put(&files, Some(&skill.hash)));
        match fetched {
            Ok(_) => {
                present.insert(skill.hash.clone());
            }
            Err(error) => crate::listen::quiet_error(&format!("fetching {}", skill.name), &error),
        }
    }
    present
}
