//! Fetches the copy of a conversation from the coordinator into a folder of its own, for it to go on
//! on this computer. Every piece is checked by its hash, and what is there after a break stays. A
//! copy that goes on being written is fetched again until it stands still.

use super::files::same_until;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use vendetta_message_log::{Part, Piece, SessionCopy, Whole, free};

/// What stays free on this computer's disk.
const ROOM: u64 = 2_000_000_000;
/// How often a copy that changed meanwhile is fetched on.
const TIMES: usize = 5;

/// Below the folder: the conversation's own files, and those it shares with its project's others.
pub const OWN: &str = "own";
pub const SHARED: &str = "shared";
const LOCK: &str = "lock";

#[derive(Deserialize)]
struct Copy {
    copy: Option<Whole>,
}

#[derive(Deserialize)]
struct Pieces {
    pieces: Option<Vec<Piece>>,
    #[serde(default)]
    data: String,
}

/// Asks the coordinator.
pub type Ask<'a> = &'a mut dyn FnMut(&str, Value) -> Result<Value>;

/// The folder one conversation is fetched into. One has it at a time, until it is dropped: a second
/// fetch would cut off what the first goes on writing.
pub struct Place {
    path: PathBuf,
    _lock: File,
}

impl Place {
    pub fn take(path: &Path) -> Result<Self> {
        folder(path)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path.join(LOCK))?;
        match lock.try_lock() {
            Ok(()) => Ok(Self {
                path: path.to_owned(),
                _lock: lock,
            }),
            Err(fs::TryLockError::WouldBlock) => {
                bail!("The conversation is being fetched already")
            }
            Err(fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn remove(self) -> Result<()> {
        Ok(fs::remove_dir_all(&self.path)?)
    }
}

/// Has the files of the copy of `conversation`, which moves to this computer, in `to`, and says how
/// whole they are. Only the files it names are of the copy as it is now.
pub fn fetch(ask: Ask, conversation: &str, to: &Place) -> Result<Whole> {
    let of = json!({ "conversation": conversation });
    let mut now = state(ask, &of)?;
    let to = to.path();
    for _ in 0..TIMES {
        room(to_come(&now, to)?, free(to)?)?;
        let mut taken = HashSet::new();
        for (files, shared) in [(&now.files, None), (&now.shared, now.folder.as_deref())] {
            let to = to.join(if shared.is_some() { SHARED } else { OWN });
            for file in files {
                let mut about = of.clone();
                about["name"] = file.name.as_str().into();
                if let Some(shared) = shared {
                    about["folder"] = shared.into();
                }
                one(ask, about, file, &to, &mut taken)?;
            }
        }
        let after = state(ask, &of)?;
        let same = after.files == now.files && after.shared == now.shared;
        now = after;
        if same {
            return Ok(now);
        }
    }
    bail!("The conversation goes on being written")
}

fn state(ask: Ask, of: &Value) -> Result<Whole> {
    let now: Copy = serde_json::from_value(ask("log_copy_of", of.clone())?)?;
    now.copy
        .context("The coordinator has no copy of the conversation")
}

/// How much of the copy is not in `to` yet.
fn to_come(whole: &Whole, to: &Path) -> Result<u64> {
    let mut needs = 0;
    for (files, below) in [(&whole.files, OWN), (&whole.shared, SHARED)] {
        for file in files {
            let there = fs::symlink_metadata(place(&to.join(below), &file.name)?);
            needs += (file.size).saturating_sub(there.map_or(0, |there| there.len()));
        }
    }
    Ok(needs)
}

fn room(needs: u64, free: u64) -> Result<()> {
    ensure!(
        needs.saturating_add(ROOM) <= free,
        "There is too little room on this computer's disk: the conversation needs {} MB more",
        needs / 1_000_000 + 1
    );
    Ok(())
}

fn folder(path: &Path) -> Result<()> {
    Ok(fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?)
}

/// Where a file of this name lies in `to`: never outside.
fn place(to: &Path, name: &str) -> Result<PathBuf> {
    let name = Path::new(name);
    let plain = name
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    ensure!(
        plain && name.file_name().is_some(),
        "A file of the copy has a name that is none"
    );
    Ok(to.join(name))
}

fn modified(file: &File) -> Result<i64> {
    let known = file.metadata()?;
    Ok(known.mtime() * 1_000_000_000 + known.mtime_nsec())
}

/// Fetches what is new of one file. One written anew at the coordinator meanwhile is left as far as
/// it is: [`fetch`] sees that it changed. `taken` has the files of the others: names that differ in
/// case alone are one file on some disks.
fn one(
    ask: Ask,
    mut about: Value,
    file: &SessionCopy,
    to: &Path,
    taken: &mut HashSet<(u64, u64)>,
) -> Result<()> {
    let path = place(to, &file.name)?;
    folder(path.parent().context("It lies in a folder")?)?;
    let open = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    let known = open.metadata()?;
    ensure!(
        taken.insert((known.dev(), known.ino())),
        "Two files of the conversation have one name on this computer's disk"
    );
    let there = known.len();
    if there == file.size && file.modified == Some(modified(&open)?) {
        return Ok(());
    }
    let mut from = 0;
    if there > 0 {
        let known: Pieces = serde_json::from_value(ask("log_copy_pieces", about.clone())?)?;
        (from, _) = same_until(&open, there, &known.pieces.unwrap_or_default())?;
        open.set_len(from)?;
    }
    while from < file.size {
        about["from"] = from.into();
        let part: Pieces = serde_json::from_value(ask("log_copy_part", about.clone())?)?;
        let Some(pieces) = part.pieces.filter(|pieces| !pieces.is_empty()) else {
            return Ok(());
        };
        let packed = STANDARD.decode(part.data)?;
        let bytes = Part { pieces, packed }.unpack();
        let bytes = bytes.context("A piece of the copy is not what its hash says")?;
        open.write_all_at(&bytes, from)?;
        from += bytes.len() as u64;
    }
    open.sync_all()?;
    if let Some(at) = file.modified.filter(|_| from == file.size) {
        open.set_modified(UNIX_EPOCH + Duration::from_nanos(at.max(0).cast_unsigned()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_message_log::{
        Chat, Copied, Error, Log, NewPiece, Owner, PIECE, Room, hash, pack,
    };

    const ROOM: Room = Room {
        accept: 0,
        delete: 0,
    };
    const NAME: &str = "projects/p/one.jsonl";

    struct Desk {
        dir: tempfile::TempDir,
        copy: Copied,
        /// When the last file put was written.
        time: i64,
    }

    impl Desk {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut home = Log::open(&dir.path().join("home"), ROOM).unwrap();
            home.put_chat(&Chat {
                id: "a".into(),
                home: "computer".into(),
                term: 1,
                harness: "echo".into(),
                conversation: Some("one".into()),
                project: None,
                title: None,
                created_ms: 0,
                read_n: 0,
                muted: false,
                moved_from: None,
            })
            .unwrap();
            let mut copy = Copied::open(&dir.path().join("copy"), ROOM).unwrap();
            copy.take(&home.changes(None, 9, usize::MAX).unwrap())
                .unwrap();
            let time = 1_700_000_000_000_000_000;
            Self { dir, copy, time }
        }

        /// Puts `bytes` at `from`, and says the file is whole.
        fn put(&mut self, folder: Option<&str>, name: &str, mut from: u64, bytes: &[u8]) {
            self.time += 1_000_000_123;
            let mut pieces = bytes.chunks(PIECE).peekable();
            while let Some(bytes) = pieces.next() {
                let piece = NewPiece {
                    hash: &hash(bytes),
                    packed: &pack(bytes).unwrap(),
                };
                let owner = Owner { chat: "a", folder };
                let modified = pieces.peek().is_none().then_some(self.time);
                (self
                    .copy
                    .put_session(owner, name, from, Some(&piece), modified))
                .unwrap();
                from += bytes.len() as u64;
            }
        }

        fn answer(&self, method: &str, params: &Value) -> Result<Value> {
            assert_eq!(params["conversation"], "one");
            let owner = Owner {
                chat: "a",
                folder: params["folder"].as_str(),
            };
            let name = params["name"].as_str().unwrap_or_default();
            Ok(match method {
                "log_copy_of" => json!({"copy": self.copy.whole(owner.chat).ok()}),
                "log_copy_pieces" => json!({"pieces": self.copy.session_pieces(owner, name)?}),
                _ => {
                    let from = params["from"].as_u64().unwrap();
                    match self.copy.session_part(owner, name, from, 512 * 1024) {
                        Err(Error::NotNext) => json!({"pieces": null}),
                        part => {
                            let part = part?;
                            json!({"pieces": part.pieces, "data": STANDARD.encode(part.packed)})
                        }
                    }
                }
            })
        }

        fn to(&self) -> PathBuf {
            self.dir.path().join("to")
        }

        fn place(&self) -> Place {
            Place::take(&self.to()).unwrap()
        }

        fn there(&self, name: &str) -> Vec<u8> {
            fs::read(self.to().join(name)).unwrap()
        }
    }

    /// No two pieces alike, and packed hardly smaller.
    fn text(bytes: usize) -> Vec<u8> {
        let mut state = 1_u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            state.to_be_bytes()
        };
        let mut text = Vec::with_capacity(bytes + 8);
        while text.len() < bytes {
            text.extend(next());
        }
        text.truncate(bytes);
        text
    }

    #[test]
    fn a_large_copy_goes_on_after_a_break_and_a_wrong_piece_is_not_taken() {
        let mut desk = Desk::new();
        let bytes = text(60_000_000);
        desk.put(None, NAME, 0, &bytes);
        desk.copy.share_folder("a", "/memory").unwrap();
        desk.put(Some("/memory"), "MEMORY.md", 0, b"remembered");

        // The link goes after a third; then a piece comes changed.
        let mut parts = 0;
        for (stop, wrong) in [(40, false), (20, true)] {
            let mut at = 0;
            let mut ask = |method: &str, params: Value| {
                let mut answer = desk.answer(method, &params)?;
                if method == "log_copy_part" {
                    at += 1;
                    parts += 1;
                    if at == stop && wrong {
                        let mut packed = STANDARD.decode(answer["data"].as_str().unwrap())?;
                        let middle = packed.len() / 2;
                        packed[middle] ^= 1;
                        answer["data"] = STANDARD.encode(packed).into();
                    } else {
                        ensure!(at < stop, "the link went");
                    }
                }
                Ok(answer)
            };
            let error = fetch(&mut ask, "one", &desk.place()).unwrap_err();
            assert_eq!(error.to_string().contains("hash"), wrong, "{error}");
            let there = desk.there("own/projects/p/one.jsonl");
            assert!(bytes.starts_with(&there));
        }
        let mut ask = |method: &str, params: Value| {
            parts += usize::from(method == "log_copy_part");
            desk.answer(method, &params)
        };
        let whole = fetch(&mut ask, "one", &desk.place()).unwrap();
        assert!(desk.there("own/projects/p/one.jsonl") == bytes);
        assert_eq!(desk.there("shared/MEMORY.md"), b"remembered");
        assert_eq!(whole, desk.copy.whole("a").unwrap());
        // Only the two that failed came twice; the last two may come together.
        let pieces = desk.copy.session_pieces("a", NAME).unwrap().len();
        assert!(parts <= pieces + 2 + 1, "{parts} of {pieces}");
        let mode = |path: &str| fs::metadata(desk.to().join(path)).unwrap().mode() & 0o777;
        assert_eq!(mode("own"), 0o700);
        assert_eq!(mode("own/projects/p/one.jsonl"), 0o600);

        // All there, nothing is asked but how it is.
        let mut asked = Vec::new();
        let mut ask = |method: &str, params: Value| {
            asked.push(method.to_owned());
            desk.answer(method, &params)
        };
        fetch(&mut ask, "one", &desk.place()).unwrap();
        assert_eq!(asked, ["log_copy_of"; 2]);
    }

    #[test]
    fn a_copy_written_on_meanwhile_comes_as_it_is_at_last() {
        let mut desk = Desk::new();
        let mut bytes = text(3 * PIECE + 100);
        desk.put(None, NAME, 0, &bytes);
        // It grows while its first piece is on its way, and then is written anew from its second.
        let mut anew = bytes[..PIECE].to_vec();
        anew.extend(text(PIECE));
        let grown = b"one more".to_vec();
        let mut changes = vec![
            (PIECE as u64, anew[PIECE..].to_vec()),
            (bytes.len() as u64, grown),
        ];
        let mut parts = 0;
        let to = desk.place();
        let mut ask = |method: &str, params: Value| {
            let answer = desk.answer(method, &params);
            if method == "log_copy_part" {
                parts += 1;
                if let Some((from, more)) = changes.pop_if(|_| parts % 2 == 1) {
                    desk.put(None, NAME, from, &more);
                }
            }
            answer
        };
        fetch(&mut ask, "one", &to).unwrap();
        bytes = anew;
        assert!(desk.there("own/projects/p/one.jsonl") == bytes);

        // One that never stands still is given up.
        let mut ask = |method: &str, params: Value| {
            if method == "log_copy_of" {
                let end = desk.copy.session_files("a").unwrap()[0].size;
                desk.put(None, NAME, end, b"on");
            }
            desk.answer(method, &params)
        };
        assert!(fetch(&mut ask, "one", &to).is_err());
    }

    #[test]
    fn no_file_comes_outside_or_on_a_disk_too_full() {
        let to = Path::new("/to");
        for name in ["../a", "/a", "a/../../b", "", "."] {
            assert!(place(to, name).is_err(), "{name}");
        }
        assert_eq!(place(to, "a/b").unwrap(), Path::new("/to/a/b"));
        // Only what is still to come needs room.
        let whole = Whole {
            files: vec![SessionCopy {
                name: "a".into(),
                size: 5,
                modified: None,
            }],
            ..Default::default()
        };
        let to = tempfile::tempdir().unwrap();
        for there in [0, 3] {
            folder(&to.path().join(OWN)).unwrap();
            fs::write(to.path().join(OWN).join("a"), vec![0; there]).unwrap();
            let needs = to_come(&whole, to.path()).unwrap();
            assert_eq!(needs, 5 - there as u64);
            assert!(room(needs, super::ROOM + needs - 1).is_err());
            assert!(room(needs, super::ROOM + needs).is_ok());
        }
    }

    #[test]
    fn a_folder_takes_one_fetch_at_a_time() {
        let mut desk = Desk::new();
        let bytes = text(3_000_000);
        desk.put(None, NAME, 0, &bytes);
        let mut second = None;
        let place = desk.place();
        let mut ask = |method: &str, params: Value| {
            if method == "log_copy_part" {
                let another = Place::take(&desk.to()).map(|_| ());
                second = Some(another.map_err(|error| error.to_string()));
            }
            desk.answer(method, &params)
        };
        fetch(&mut ask, "one", &place).unwrap();
        assert!(second.unwrap().unwrap_err().contains("already"));
        assert!(desk.there("own/projects/p/one.jsonl") == bytes);
        // It is let go with the first.
        drop(place);
        desk.place().remove().unwrap();
        assert!(!desk.to().exists());
    }

    #[test]
    fn two_names_of_one_file_are_refused() {
        let mut desk = Desk::new();
        desk.copy.share_folder("a", "/memory").unwrap();
        for (name, text) in [("NOTES.md", "of one"), ("notes.md", "of the other")] {
            desk.put(Some("/memory"), name, 0, text.as_bytes());
        }
        // As on a disk that knows no case, whichever this one is.
        let shared = desk.to().join(SHARED);
        folder(&shared).unwrap();
        fs::write(shared.join("NOTES.md"), "").unwrap();
        let _ = fs::hard_link(shared.join("NOTES.md"), shared.join("notes.md"));
        let mut ask = |method: &str, params: Value| desk.answer(method, &params);
        let error = fetch(&mut ask, "one", &desk.place()).unwrap_err();
        assert!(error.to_string().contains("one name"), "{error}");
        assert_eq!(desk.there("shared/NOTES.md"), b"of one");
    }
}
