//! Pictures drawn for conversations by the plugin that holds `draws_pictures`
//! (docs/protocol.md, "Pictures"): each a PNG in `$STATE/pictures/`, named by
//! its content (`gen-SHA256.png`), and `$STATE/pictures.json`, which
//! conversation has which, at which style. Listings carry a conversation's
//! `picture` only while an enabled plugin holds the role; a picture goes with
//! its conversation's deletion, or in a daily [`Sweep`]. The conversations to draw are those listings
//! showed ([`mark`] records them), so asking for targets lists nothing.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// A picture's most bytes.
pub const MAX_BYTES: usize = 64 * 1024;
/// A style name's most bytes.
const STYLE: usize = 64;
/// The most conversations the store holds pictures for, and listings' it
/// remembers.
const LIMIT: usize = 16384;
const INDEX: &str = "pictures.json";
const FOLDER: &str = "pictures";
const PREFIX: &str = "gen-";
/// How often a place is asked which of its conversations are gone, and how
/// soon again after it could not tell.
const SWEEP: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);
/// The most conversations `list_history` names in one call.
const ASKED: usize = 256;

/// One conversation's picture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drawn {
    pub id: String,
    pub style: String,
}

type Index = BTreeMap<String, Drawn>;

vendetta_instance::instance_local! {
    /// An enabled plugin holds `draws_pictures`.
    static DRAWING: AtomicBool = AtomicBool::new(false);
}

vendetta_instance::instance_local! {
    /// The conversations [`targets`] last listed: a report names one of them.
    static OFFERED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

/// The conversations listings showed, by key, with their projects: what
/// [`targets`] draws from. Its generation moves when one is new.
#[derive(Default)]
struct Seen {
    conversations: BTreeMap<String, String>,
    generation: u64,
}

vendetta_instance::instance_local! {
    static SEEN: Mutex<Seen> = Mutex::new(Seen {
        conversations: BTreeMap::new(),
        generation: 0,
    });
}

vendetta_instance::instance_local! {
    /// The index, read once from the state folder it was read from.
    static LOADED: Mutex<Option<(PathBuf, Index)>> = Mutex::new(None);
}

vendetta_instance::instance_local! {
    static SWEEPS: Mutex<Sweeps> = Mutex::new(Sweeps {
        running: false,
        next: None,
        due: BTreeMap::new(),
    });
}

type Publisher = Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>;

vendetta_instance::instance_local! {
    /// The worker's events, once its control socket serves.
    static PUBLISH: std::sync::OnceLock<Publisher> = std::sync::OnceLock::new();
}

/// Tells clients through the worker's events when drawing turns on or off.
pub fn publish_with(publisher: Publisher) {
    let _ = PUBLISH.set(publisher);
}

/// Set at startup, and again when the worker reloads its config. When an
/// enabled holder of `draws_pictures` comes or goes, listings gain or lose
/// their pictures: `agents` and `history` events have clients list again.
pub fn configure(plugins: &vendetta_plugins::Plugins) {
    let drawing = vendetta_plugins::enabled_plugins(plugins)
        .any(|(name, plugin)| plugin.manifest(name).draws_pictures);
    if DRAWING.swap(drawing, Ordering::Relaxed) != drawing
        && let Some(publish) = PUBLISH.get()
    {
        publish(&vendetta_protocol::Event::Agents);
        publish(&vendetta_protocol::Event::History);
    }
}

/// Whether an enabled plugin draws pictures, so listings carry them.
pub fn drawing() -> bool {
    DRAWING.load(Ordering::Relaxed)
}

/// Sets it directly: tests' stand-in for [`configure`].
pub fn set_drawing(drawing: bool) {
    DRAWING.store(drawing, Ordering::Relaxed);
}

fn root() -> PathBuf {
    vendetta_protocol_rt::state_directory()
}

/// Runs `with` on the index, read first when this state folder's is not.
fn with_index<T>(with: impl FnOnce(&PathBuf, &mut Index) -> Result<T>) -> Result<T> {
    let root = root();
    let mut loaded = LOADED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if loaded.as_ref().is_none_or(|(at, _)| *at != root) {
        let index: Index =
            vendetta_protocol_rt::load_json(&root.join(INDEX), 4 * 1024 * 1024).unwrap_or_default();
        *loaded = Some((root.clone(), index));
    }
    let (_, index) = loaded.as_mut().expect("loaded");
    with(&root, index)
}

fn save(root: &std::path::Path, index: &Index) -> Result<()> {
    vendetta_protocol_rt::write_private(&root.join(INDEX), &serde_json::to_vec(index)?)
}

/// Whether `id` names a drawn picture: `gen-` and 64 lowercase hex digits.
pub fn valid_id(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Whether `style` names a style: 1 to 64 of `a-z`, `0-9`, `-`, `.`.
pub fn valid_style(style: &str) -> bool {
    !style.is_empty()
        && style.len() <= STYLE
        && style
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.".contains(&byte))
}

/// Checks `png` is a square PNG of at most [`MAX_BYTES`].
fn check_png(png: &[u8]) -> Result<()> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    ensure!(
        png.len() <= MAX_BYTES,
        "a picture is at most {MAX_BYTES} bytes"
    );
    ensure!(
        png.len() >= 33 && png.starts_with(SIGNATURE) && &png[12..16] == b"IHDR",
        "a picture is a PNG"
    );
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().expect("4 bytes"));
    let (width, height) = (side(16), side(20));
    ensure!(
        width > 0 && width == height && width <= 1024,
        "a picture is a square PNG of at most 1024 pixels a side"
    );
    Ok(())
}

/// A listed conversation's key and project, unless it is never drawn here:
/// the Master's, or another person's. Another worker's is drawn here too,
/// the same bytes as there, so this worker's apps fetch it from this one.
fn drawable(entry: &Value) -> Option<(&str, &str)> {
    let key = entry["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())?;
    if entry["master"] == true || !entry["shared"].is_null() {
        return None;
    }
    let project = [&entry["project_id"], &entry["project"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|project| !project.is_empty())
        .unwrap_or_default();
    Some((key, project))
}

/// Remembers the drawable conversations `entries` list.
fn record(entries: &[Value]) {
    let mut seen = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut new = false;
    for (key, project) in entries.iter().filter_map(drawable) {
        if seen.conversations.contains_key(key) || seen.conversations.len() >= LIMIT {
            continue;
        }
        seen.conversations
            .insert(key.to_owned(), project.to_owned());
        new = true;
    }
    if new {
        seen.generation += 1;
    }
}

/// The generation of the conversations listings showed: 0 until one did.
pub fn generation() -> u64 {
    SEEN.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .generation
}

/// The conversations listings showed without a picture at `style`, each with
/// its project and its place among the project's conversations: those drawn
/// at `style` first, then these in key order; and the generation they are of.
pub fn targets(style: &str) -> Result<(Vec<Target>, u64)> {
    ensure!(
        valid_style(style),
        "a style is 1 to {STYLE} of a-z, 0-9, - and ."
    );
    let (projects, generation) = {
        let seen = SEEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        (seen.conversations.clone(), seen.generation)
    };
    with_index(|_, index| {
        let mut drawn: HashMap<&str, u32> = HashMap::new();
        for (key, project) in &projects {
            if index.get(key).is_some_and(|picture| picture.style == style) {
                *drawn.entry(project).or_default() += 1;
            }
        }
        let mut targets = Vec::new();
        for (key, project) in &projects {
            if index.get(key).is_some_and(|picture| picture.style == style) {
                continue;
            }
            let place = drawn.entry(project).or_default();
            targets.push(Target {
                conversation_key: key.clone(),
                project: project.clone(),
                index: *place,
            });
            *place += 1;
        }
        *OFFERED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = targets
            .iter()
            .map(|target| target.conversation_key.clone())
            .collect();
        Ok((targets, generation))
    })
}

/// A conversation the plugin draws a picture for.
pub use vendetta_protocol::rpc::ui::PictureTarget as Target;

/// Keeps `png` as `key`'s picture at `style`, replacing any other: its ID,
/// and whether the conversation's picture changed. `key` is one the last
/// [`targets`] listed.
pub fn report(key: &str, style: &str, png: &[u8]) -> Result<(String, bool)> {
    ensure!(
        OFFERED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(key),
        "picture_targets did not list {key}"
    );
    ensure!(
        valid_style(style),
        "a style is 1 to {STYLE} of a-z, 0-9, - and ."
    );
    check_png(png)?;
    let id = format!("{PREFIX}{:x}", Sha256::digest(png));
    with_index(|root, index| {
        let drawn = Drawn {
            id: id.clone(),
            style: style.to_owned(),
        };
        if index.get(key) == Some(&drawn) {
            return Ok((id.clone(), false));
        }
        ensure!(
            index.contains_key(key) || index.len() < LIMIT,
            "too many pictures"
        );
        let folder = root.join(FOLDER);
        let file = folder.join(format!("{id}.png"));
        if !file.exists() {
            vendetta_protocol_rt::write_private(&file, png)?;
        }
        let previous = index.insert(key.to_owned(), drawn);
        if let Err(error) = save(root, index) {
            match previous {
                Some(previous) => index.insert(key.to_owned(), previous),
                None => index.remove(key),
            };
            return Err(error);
        }
        let changed = previous.as_ref().is_none_or(|before| before.id != id);
        if let Some(before) = previous {
            remove_unused(root, index, &before.id);
        }
        Ok((id.clone(), changed))
    })
}

/// Removes picture `id`'s file once no conversation has it.
fn remove_unused(root: &std::path::Path, index: &Index, id: &str) {
    if !index.values().any(|picture| picture.id == id) {
        let _ = std::fs::remove_file(root.join(FOLDER).join(format!("{id}.png")));
    }
}

/// Picture `id`'s bytes.
pub fn read(id: &str) -> Result<Vec<u8>> {
    if !valid_id(id) {
        bail!("not_found: no picture {id}");
    }
    let path = root().join(FOLDER).join(format!("{id}.png"));
    let bytes = std::fs::read(&path).with_context(|| format!("not_found: no picture {id}"))?;
    ensure!(bytes.len() <= MAX_BYTES, "not_found: no picture {id}");
    Ok(bytes)
}

/// Forgets the pictures of deleted conversations `gone`, and their files
/// once no other conversation has them; whether any went.
pub fn forget(gone: &[String]) -> bool {
    let mut offered = OFFERED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    offered.retain(|key| !gone.contains(key));
    drop(offered);
    SEEN.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .conversations
        .retain(|key, _| !gone.contains(key));
    with_index(|root, index| {
        let removed: Vec<Drawn> = gone.iter().filter_map(|key| index.remove(key)).collect();
        if removed.is_empty() {
            return Ok(false);
        }
        save(root, index)?;
        for picture in removed {
            remove_unused(root, index, &picture.id);
        }
        Ok(true)
    })
    .unwrap_or_else(|error| {
        eprintln!("Pictures: deleted conversations' pictures were not forgotten: {error:#}");
        false
    })
}

/// A look for pictures of conversations that are gone, one at a time.
pub struct Sweep(());

impl Drop for Sweep {
    fn drop(&mut self) {
        sweeps().running = false;
    }
}

/// Which looks are due.
struct Sweeps {
    running: bool,
    /// When a place is next due; at once until one was asked.
    next: Option<Instant>,
    due: BTreeMap<Place, Instant>,
}

fn sweeps() -> std::sync::MutexGuard<'static, Sweeps> {
    SWEEPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The look that is due, if one is and none runs.
pub fn due_sweep() -> Option<Sweep> {
    let mut sweeps = sweeps();
    if sweeps.running || sweeps.next.is_some_and(|next| Instant::now() < next) {
        return None;
    }
    sweeps.running = true;
    Some(Sweep(()))
}

impl Sweep {
    /// Asks each place that is due, once a [`SWEEP`], and forgets the pictures
    /// of its conversations that are gone. `holds`, asked of at most [`ASKED`]
    /// keys of one place at a time, says which of them are live or recorded
    /// there, at any age; `None` when it cannot tell for certain, which keeps
    /// them, and that place is asked again after a [`RETRY`]. A listing never
    /// says it: each holds only a place's newest conversations.
    pub fn run(self, mut holds: impl FnMut(&[String]) -> Option<HashSet<String>>) {
        let mut places: BTreeMap<Place, Vec<String>> = BTreeMap::new();
        let _ = with_index(|_, index| {
            for key in index.keys() {
                if let Some(place) = place_of(key) {
                    places.entry(place).or_default().push(key.clone());
                }
            }
            Ok(())
        });
        let due = std::mem::take(&mut sweeps().due);
        let mut next = BTreeMap::new();
        let mut gone = Vec::new();
        for (place, keys) in places {
            if let Some(at) = due.get(&place).filter(|at| Instant::now() < **at) {
                next.insert(place, *at);
                continue;
            }
            let mut again = SWEEP;
            for keys in keys.chunks(ASKED) {
                match holds(keys) {
                    Some(held) => {
                        gone.extend(keys.iter().filter(|key| !held.contains(*key)).cloned());
                    }
                    None => again = RETRY,
                }
            }
            next.insert(place, Instant::now() + again);
        }
        {
            let mut sweeps = sweeps();
            let first = next.values().min().copied();
            sweeps.next = Some(first.unwrap_or_else(|| Instant::now() + SWEEP));
            sweeps.due = next;
        }
        if !gone.is_empty() {
            forget(&gone);
        }
    }
}

/// A worker's id (empty for this one) and a sandbox's name (empty for none).
type Place = (String, String);

/// Who holds `key`'s conversation; `None` for a person's, theirs to say.
fn place_of(key: &str) -> Option<Place> {
    let (worker, inner) = vendetta_protocol::worker_identity(key).unwrap_or(("", key));
    let (sandbox, inner) = vendetta_protocol::sandbox_identity(inner).unwrap_or(("", inner));
    (vendetta_protocol::conversation_identity(inner).is_some()
        || vendetta_protocol::process_identity(inner).is_some())
    .then(|| (worker.to_owned(), sandbox.to_owned()))
}

/// Every conversation's picture, by its key; none while nothing draws here.
pub fn all() -> Vec<(String, String)> {
    if !drawing() {
        return Vec::new();
    }
    with_index(|_, index| {
        let all = index
            .iter()
            .map(|(key, drawn)| (key.clone(), drawn.id.clone()));
        Ok(all.collect())
    })
    .unwrap_or_default()
}

/// Whether the conversations to draw are to be listed now: at first, and
/// again in a while, as those of other workers may be listed to nobody here.
pub fn due_look() -> bool {
    const LOOK: Duration = Duration::from_secs(10);
    vendetta_instance::instance_local! {
        static LOOKED: Mutex<Option<Instant>> = Mutex::new(None);
    }
    let mut looked = (LOOKED.lock()).unwrap_or_else(|poisoned| poisoned.into_inner());
    let due = looked.is_none_or(|at| at.elapsed() >= LOOK);
    if due {
        *looked = Some(Instant::now());
    }
    due
}

/// Remembers the conversations `entries` list, for [`targets`], and adds
/// `picture` to each that has one, while an enabled plugin draws them.
pub fn mark(entries: &mut [Value]) {
    if !drawing() {
        return;
    }
    record(entries);
    let _ = with_index(|_, index| {
        if index.is_empty() {
            return Ok(());
        }
        for entry in entries.iter_mut() {
            let picture = entry["conversation_key"]
                .as_str()
                .and_then(|key| index.get(key));
            if let (Some(picture), Some(object)) = (picture, entry.as_object_mut()) {
                object.insert("picture".into(), Value::String(picture.id.clone()));
            }
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png(side: u32, salt: u8) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(side.to_be_bytes());
        bytes.extend(side.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, salt, 0, 0, 0, 0]);
        bytes
    }

    /// Runs `test` as a worker of its own, on a state folder of its own.
    fn isolated(test: impl FnOnce()) {
        let dir = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("pictures");
        instance.set_var("XDG_STATE_HOME", dir.path());
        instance.run(test);
    }

    #[test]
    fn a_picture_is_kept_by_content_listed_and_goes_with_its_conversation() {
        isolated(a_picture_is_kept);
    }

    fn a_picture_is_kept() {
        set_drawing(true);
        let listed = [
            json!({"conversation_key": "a", "project_id": "p"}),
            json!({"conversation_key": "b", "project_id": "p"}),
            json!({"conversation_key": "c", "project": "q"}),
            json!({"conversation_key": "m", "project_id": "p", "master": true}),
            json!({"conversation_key": "w", "project_id": "p", "worker": {"name": "x"}}),
        ];
        assert_eq!(generation(), 0, "no listing yet");
        mark(&mut listed.to_vec());
        let generation_one = generation();
        assert!(generation_one > 0);
        // A listing of nothing new leaves the generation.
        mark(&mut listed[..2].to_vec());
        assert_eq!(generation(), generation_one);
        let (all, at) = targets("v1").unwrap();
        assert_eq!(at, generation_one);
        let shown: Vec<(&str, &str, u32)> = all
            .iter()
            .map(|t| (t.conversation_key.as_str(), t.project.as_str(), t.index))
            .collect();
        // Another worker's conversation is drawn here too; the Master's never.
        assert_eq!(
            shown,
            [("a", "p", 0), ("b", "p", 1), ("c", "q", 0), ("w", "p", 2)]
        );

        let (id, changed) = report("a", "v1", &png(256, 1)).unwrap();
        assert!(changed && valid_id(&id), "{id}");
        assert_eq!(
            report("a", "v1", &png(256, 1)).unwrap(),
            (id.clone(), false)
        );
        // Another conversation with the same bytes shares the file.
        assert_eq!(report("b", "v1", &png(256, 1)).unwrap().0, id);
        assert_eq!(read(&id).unwrap(), png(256, 1));
        let (left, _) = targets("v1").unwrap();
        assert_eq!(left.len(), 2);
        assert_eq!((left[0].conversation_key.as_str(), left[0].index), ("c", 0));
        // A new style draws every one again, past those drawn at it.
        assert_eq!(targets("v2").unwrap().0.len(), 4);
        targets("v1").unwrap();
        let (theirs, _) = report("w", "v1", &png(256, 2)).unwrap();

        let mut entries = listed.to_vec();
        mark(&mut entries);
        assert_eq!(entries[0]["picture"], id.as_str());
        assert!(entries[2].get("picture").is_none());
        // Another worker's entry, its own picture dropped, gets this worker's.
        assert_eq!(entries[4]["picture"], theirs.as_str());
        set_drawing(false);
        let mut hidden = listed.to_vec();
        mark(&mut hidden);
        assert!(hidden[0].get("picture").is_none());

        assert!(forget(&["a".into()]));
        assert_eq!(read(&id).unwrap(), png(256, 1), "b still has it");
        assert!(forget(&["b".into()]));
        assert!(read(&id).is_err());
        assert!(!forget(&["b".into()]));
        let (left, _) = targets("v1").unwrap();
        assert!(
            left.iter().all(|t| t.conversation_key != "b"),
            "a deleted one is no target"
        );
        // A new conversation moves the generation.
        set_drawing(true);
        mark(&mut [json!({"conversation_key": "d", "project_id": "p"})]);
        assert!(generation() > generation_one);
    }

    #[test]
    fn a_picture_goes_once_the_place_of_its_conversation_says_it_is_gone() {
        isolated(a_picture_goes_once_it_is_gone);
    }

    fn a_picture_goes_once_it_is_gone() {
        set_drawing(true);
        let own =
            |session: &str| vendetta_protocol::conversation_key("b", "claude", 1, "1", session);
        let theirs = |worker: &str, session: &str| {
            vendetta_protocol::worker_key(worker, &own(session)).unwrap()
        };
        let (b, c) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        let boxed = |session: &str| vendetta_protocol::sandbox_key("shop", &own(session)).unwrap();
        let peer = vendetta_protocol::peer_key("ana", &own("peer")).unwrap();
        let keys = [
            own("kept"),
            own("gone"),
            boxed("boxed"),
            theirs(b, "kept"),
            theirs(b, "gone"),
            theirs(b, "shared"),
            theirs(c, "unheard"),
            peer.clone(),
        ];
        let entries: Vec<Value> = keys
            .iter()
            .map(|key| json!({"conversation_key": key, "project_id": "p"}))
            .collect();
        mark(&mut entries.clone());
        targets("v1").unwrap();
        let ids: Vec<String> = keys
            .iter()
            .enumerate()
            .map(|(salt, key)| {
                // The other worker's gone one and another share their bytes.
                let salt = if *key == keys[5] { 4 } else { salt as u8 };
                report(key, "v1", &png(64, salt)).unwrap().0
            })
            .collect();

        // Each place is asked of its own alone, a person of nothing. The
        // sandbox and worker c cannot tell.
        let mut asked = Vec::new();
        let answer = |asked: &mut Vec<Vec<String>>, held: &[&String], keys_asked: &[String]| {
            asked.push(keys_asked.to_vec());
            (keys_asked != [keys[2].clone()] && keys_asked != [keys[6].clone()])
                .then(|| held.iter().map(|key| (*key).clone()).collect())
        };
        let sweep = due_sweep().unwrap();
        assert!(due_sweep().is_none(), "one at a time");
        sweep.run(|keys_asked| answer(&mut asked, &[&keys[0], &keys[3], &keys[5]], keys_asked));
        asked.iter_mut().for_each(|keys| keys.sort());
        asked.sort();
        let place = |of: &[usize]| {
            let mut keys: Vec<String> = of.iter().map(|at| keys[*at].clone()).collect();
            keys.sort();
            keys
        };
        let mut places = [place(&[0, 1]), place(&[2]), place(&[3, 4, 5]), place(&[6])];
        places.sort();
        assert_eq!(asked, places);
        for (at, id) in ids.iter().enumerate() {
            // The other worker's gone one's file is still another's.
            assert_eq!(read(id).is_ok(), at != 1, "{}", keys[at]);
        }
        let mut listing = entries.clone();
        mark(&mut listing);
        for (at, entry) in listing.iter().enumerate() {
            assert_eq!(entry.get("picture").is_some(), at != 1 && at != 4);
        }

        // None is due at once; those that could not tell are before a day, alone.
        assert!(due_sweep().is_none(), "too soon");
        let next = || sweeps().next.unwrap() - Instant::now();
        assert!(next() <= RETRY);
        let later = |sweeps: &mut Sweeps, passed: Duration| {
            sweeps.next = sweeps.next.map(|at| at - passed);
            sweeps.due.values_mut().for_each(|at| *at -= passed);
        };
        later(&mut sweeps(), RETRY);
        asked.clear();
        due_sweep()
            .unwrap()
            .run(|keys_asked| answer(&mut asked, &[], keys_asked));
        asked.sort();
        let mut unsure = [place(&[2]), place(&[6])];
        unsure.sort();
        assert_eq!(asked, unsure);
        later(&mut sweeps(), SWEEP);
        due_sweep().unwrap().run(|_| Some(HashSet::new()));
        assert!(next() > RETRY);
        for (at, id) in ids.iter().enumerate() {
            assert_eq!(read(id).is_ok(), at == 7, "{}", keys[at]);
        }
    }

    #[test]
    fn turning_the_drawing_plugin_on_or_off_has_clients_list_again() {
        isolated(turning_drawing_on_or_off);
    }

    fn turning_drawing_on_or_off() {
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        publish_with(Box::new(move |event| {
            seen.lock().unwrap().push(format!("{event:?}"));
        }));
        let plugins = |toml: &str| -> vendetta_plugins::Plugins { toml::from_str(toml).unwrap() };
        let on = plugins("[pictures]\ncommand = [\"/bin/true\"]\n");
        let off = plugins("[pictures]\ncommand = [\"/bin/true\"]\nenabled = false\n");
        let take = || std::mem::take(&mut *events.lock().unwrap());

        configure(&on);
        assert!(drawing());
        assert_eq!(take(), ["Agents", "History"]);
        configure(&on);
        assert!(take().is_empty(), "nothing changed");
        configure(&off);
        assert!(!drawing());
        assert_eq!(take(), ["Agents", "History"]);
        configure(&plugins(""));
        assert!(take().is_empty(), "still off");
    }

    #[test]
    fn only_a_small_square_png_is_a_picture() {
        isolated(only_a_small_square_png);
    }

    fn only_a_small_square_png() {
        set_drawing(true);
        mark(&mut [json!({"conversation_key": "a"})]);
        targets("v1").unwrap();
        assert!(report("unlisted", "v1", &png(256, 0)).is_err());
        assert!(report("a", "v1", &png(256, 0)[..20]).is_err());
        assert!(report("a", "v1", b"GIF89a not a png at all, long enough").is_err());
        let mut wide = png(256, 0);
        wide[19] = 1;
        assert!(report("a", "v1", &wide).is_err());
        let mut big = png(256, 0);
        big.resize(MAX_BYTES + 1, 0);
        assert!(report("a", "v1", &big).is_err());
        assert!(report("a", "", &png(256, 0)).is_err());
        assert!(report("a", "Bad Style", &png(256, 0)).is_err());
        assert!(read("gen-../../etc/passwd").is_err());
        assert!(read(&format!("gen-{}", "0".repeat(64))).is_err());
    }
}
