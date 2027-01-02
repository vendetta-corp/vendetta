//! The tools plugin's side of the library, which runs on one computer of the
//! fleet (or this one, with no coordinator): its manifest as it last said it,
//! and each skill it lists in the verified store, fetched by hash. The last
//! manifest stays while the library is away.
use super::ServerState;
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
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

/// What the worker holds of the library now.
#[derive(Clone, Debug, Default)]
pub struct Held {
    pub manifest: Option<Manifest>,
    /// The library answered last time it was asked.
    pub connected: bool,
    /// Hashes of the manifest's skills that are in the store.
    pub present: BTreeSet<String>,
    /// Each server's trouble and tools, as the library's gateway last said.
    pub servers: BTreeMap<String, ServerState>,
}

pub struct Consumer {
    pub store: Arc<Store>,
    /// The worker's socket the library is reached through.
    socket: PathBuf,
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

    /// The library, through `socket`, kept in `store`.
    pub fn new(socket: PathBuf, store: Arc<Store>, kept: PathBuf) -> Self {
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
            servers: BTreeMap::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (thread_held, thread_stop) = (held.clone(), stop.clone());
        let thread_store = store.clone();
        let sink = socket.clone();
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
            socket: sink,
            held,
            stop,
        }
    }

    /// Sends a live skill's files to the library that holds it.
    pub fn put_live(&self, name: &str, files: &[vendetta_library::File]) -> Result<()> {
        let stream = connect(&self.socket)?;
        wire::call(stream, &json!({"op": "put_live", "name": name}), files).map(drop)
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
        if let Some(servers) = line.get("servers") {
            let servers = serde_json::from_value(servers.clone())?;
            let mut held = held.lock().unwrap();
            (held.servers, held.connected) = (servers, true);
            continue;
        }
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
        let mut held = held.lock().unwrap();
        held.manifest = Some(manifest);
        held.connected = true;
        held.present = present;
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
