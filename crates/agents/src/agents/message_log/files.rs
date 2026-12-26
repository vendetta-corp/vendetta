//! Copies the harness's own files of each chat to the coordinator, whole and as they are, once the
//! log itself is copied: a piece at a time, resting three times as long as each took, and the log
//! goes first again after every piece.
//!
//! What the copy has is asked once a link for each chat. A file that grew after what was sent is
//! read on from there; any other change has its pieces compared, and those from the first that
//! differs are sent. A file its harness removed, or left empty, stays in the copy.

use super::{Key, session};
use crate::agents::harness_link;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::PathBuf,
    sync::Mutex,
};
use vendetta_harness::wire::SessionFile;
use vendetta_message_log::{PIECE, Piece, SessionCopy, hash, pack};

/// How much before the end of what was sent tells whether the file only grew.
const TAIL: u64 = 4096;

/// A chat whose files may have changed.
#[derive(Clone)]
pub(super) struct Look {
    pub chat: String,
    pub transcript: Option<PathBuf>,
    pub live: bool,
    pub updated_ms: i64,
}

vendetta_instance::instance_local! {
    static LOOKS: Mutex<HashMap<Key, Look>> = Mutex::new(HashMap::new());
}

fn looks() -> std::sync::MutexGuard<'static, HashMap<Key, Look>> {
    LOOKS.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Has the files of these chats looked at, soon.
pub(super) fn look(at: impl IntoIterator<Item = (Key, Look)>) {
    let mut looks = looks();
    let before = looks.len();
    looks.extend(at);
    let any = !looks.is_empty() || before > 0;
    drop(looks);
    if any {
        super::copier::files_changed();
    }
}

pub(super) fn forget(key: &Key) {
    looks().remove(key);
}

/// Of a file: as it was sent last.
struct Sent {
    size: u64,
    modified: Option<i64>,
    /// The hash of its last bytes, when this process sent or compared them.
    tail: Option<String>,
}

/// What the copy answers to a piece.
#[derive(Deserialize)]
struct Put {
    taken: bool,
    full: bool,
}

#[derive(Deserialize)]
struct Known {
    /// None when the copy has no such chat.
    files: Option<Vec<SessionCopy>>,
}

#[derive(Deserialize)]
struct Pieces {
    pieces: Vec<Piece>,
}

/// How a chat's files are sent: a call on the link, which rests after it, and what goes first.
pub(super) trait Way {
    type Stop: From<anyhow::Error>;
    fn ask(&mut self, method: &str, params: Value) -> Result<Value, Self::Stop>;
    /// Before the next piece: anything more pressing is done.
    fn first(&mut self) -> Result<(), Self::Stop>;
    fn full(&self) -> Self::Stop;
}

#[derive(Default)]
pub(super) struct Files {
    /// By chat, then name; of the chats the copy was asked of on this link.
    sent: HashMap<String, HashMap<String, Sent>>,
}

fn answer<T: serde::de::DeserializeOwned>(value: Value) -> anyhow::Result<T> {
    Ok(serde_json::from_value(value)?)
}

impl Files {
    /// The copy may be another, or behind: it is asked again.
    pub(super) fn ask_again(&mut self) {
        self.sent.clear();
    }

    /// Sends what is new of the chats to be looked at, running ones first, then the newest.
    pub(super) fn copy<W: Way>(&mut self, way: &mut W) -> Result<(), W::Stop> {
        loop {
            let next = {
                let mut looks = looks();
                let newest = looks
                    .iter()
                    .max_by_key(|(_, look)| (look.live, look.updated_ms));
                let Some(key) = newest.map(|(key, _)| key.clone()) else {
                    return Ok(());
                };
                let look = looks.remove(&key).expect("it was just found");
                (key, look)
            };
            let (key, look) = next;
            if let Err(stop) = self.chat(way, &key, &look) {
                // Unless it is to be looked at anew already.
                looks().entry(key).or_insert(look);
                return Err(stop);
            }
        }
    }

    fn chat<W: Way>(&mut self, way: &mut W, key: &Key, look: &Look) -> Result<(), W::Stop> {
        // One that fails is asked again at the next look; its words may quote the files.
        let Ok(harness) = harness_link::link(&key.0) else {
            return Ok(());
        };
        let session = session(key, look.transcript.as_deref());
        let Ok(Some(files)) = harness.get().session_files(&session) else {
            return Ok(());
        };
        self.send(way, &look.chat, &files)
    }

    pub(super) fn send<W: Way>(
        &mut self,
        way: &mut W,
        chat: &str,
        files: &[SessionFile],
    ) -> Result<(), W::Stop> {
        if !self.sent.contains_key(chat) {
            let known: Known = answer(way.ask("log_session_at", json!({ "chat": chat }))?)?;
            let Some(known) = known.files else {
                return Ok(());
            };
            let known = known.into_iter().map(|file| {
                let sent = Sent {
                    size: file.size,
                    modified: file.modified,
                    tail: None,
                };
                (file.name, sent)
            });
            self.sent.insert(chat.to_owned(), known.collect());
        }
        for file in files {
            // The chat is asked of again when a piece was not taken.
            let Some(sent) = self.sent.get(chat) else {
                return Ok(());
            };
            let same = sent
                .get(&file.name)
                .is_some_and(|sent| sent.size == file.size && sent.modified == Some(file.modified));
            if same || file.size == 0 {
                continue;
            }
            self.file(way, chat, file)?;
        }
        Ok(())
    }

    fn file<W: Way>(&mut self, way: &mut W, chat: &str, file: &SessionFile) -> Result<(), W::Stop> {
        // It may be gone, or be something else by now: the next look tells.
        let Ok(open) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&file.path)
        else {
            return Ok(());
        };
        let known = self.sent.get(chat).and_then(|sent| sent.get(&file.name));
        let size = known.map_or(0, |sent| sent.size);
        let grew = size < file.size
            && known.is_some_and(|sent| {
                sent.tail.is_some() && sent.tail == tail(&open, sent.size).ok()
            });
        let mut from = if grew || size == 0 {
            size
        } else {
            let asked = json!({"chat": chat, "name": file.name});
            let known: Pieces = answer(way.ask("log_session_pieces", asked)?)?;
            match same_until(&open, file.size, &known.pieces) {
                Ok(same) => same,
                Err(_) => return Ok(()),
            }
        };
        loop {
            way.first()?;
            let mut bytes = vec![0; PIECE.min((file.size - from) as usize)];
            // Cut meanwhile, it is seen to be so at the next look.
            if open.read_exact_at(&mut bytes, from).is_err() {
                return Ok(());
            }
            let to = from + bytes.len() as u64;
            let modified = (to == file.size).then_some(file.modified);
            let mut piece = json!({"chat": chat, "name": file.name, "from": from,
                "modified": modified});
            if !bytes.is_empty() {
                let packed = pack(&bytes).map_err(anyhow::Error::from)?;
                piece["hash"] = hash(&bytes).into();
                piece["data"] = STANDARD.encode(packed).into();
            }
            let put: Put = answer(way.ask("log_session_put", piece)?)?;
            if put.full {
                return Err(way.full());
            }
            let Some(sent) = self.sent.get_mut(chat).filter(|_| put.taken) else {
                // Deleted, or not what was thought to be there.
                self.sent.remove(chat);
                return Ok(());
            };
            let now = Sent {
                size: to,
                modified,
                tail: tail(&open, to).ok(),
            };
            sent.insert(file.name.clone(), now);
            from = to;
            if modified.is_some() {
                return Ok(());
            }
        }
    }
}

/// The hash of the last bytes before `end`.
fn tail(file: &File, end: u64) -> io::Result<String> {
    let mut last = vec![0; end.min(TAIL) as usize];
    let from = end - last.len() as u64;
    file.read_exact_at(&mut last, from)?;
    Ok(hash(&last))
}

/// How far a file of `size` bytes is made of `pieces`.
fn same_until(file: &File, size: u64, pieces: &[Piece]) -> io::Result<u64> {
    let mut same = 0;
    let mut bytes = Vec::new();
    for piece in pieces {
        if piece.size > PIECE as u64 || same + piece.size > size {
            break;
        }
        bytes.resize(piece.size as usize, 0);
        file.read_exact_at(&mut bytes, same)?;
        if hash(&bytes) != piece.hash {
            break;
        }
        same += piece.size;
    }
    Ok(same)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};
    use vendetta_message_log::{Chat, Copied, Error, Log, NewPiece, Room};

    const ROOM: Room = Room {
        accept: 0,
        delete: 0,
    };

    /// A copy, asked without a link; the unpacked bytes it was sent, and what it was asked.
    struct Direct {
        copy: Copied,
        sent: usize,
        asked: Vec<String>,
    }

    impl Way for Direct {
        type Stop = anyhow::Error;

        fn ask(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
            self.asked.push(method.to_owned());
            let text = |name: &str| params[name].as_str().unwrap_or_default();
            let (chat, name) = (text("chat"), text("name"));
            Ok(match method {
                "log_session_at" => json!({"files": self.copy.session_files(chat).ok()}),
                "log_session_pieces" => {
                    json!({"pieces": self.copy.session_pieces(chat, name)?})
                }
                "log_session_put" => {
                    let packed = params["data"].as_str().map(|data| STANDARD.decode(data));
                    let packed = packed.transpose()?;
                    let piece = packed.as_ref().map(|packed| NewPiece {
                        hash: text("hash"),
                        packed,
                    });
                    let from = params["from"].as_u64().unwrap();
                    let modified = params["modified"].as_i64();
                    let put = (self.copy).put_session(chat, name, from, piece.as_ref(), modified);
                    let taken = !matches!(put, Err(Error::NotNext));
                    if taken {
                        put?;
                        let files = self.copy.session_files(chat)?;
                        let size = files.iter().find(|file| file.name == name).unwrap().size;
                        self.sent += (size - from) as usize;
                    }
                    json!({"taken": taken, "full": false})
                }
                other => panic!("{other}"),
            })
        }

        fn first(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn full(&self) -> anyhow::Error {
            anyhow::anyhow!("full")
        }
    }

    fn file(path: &Path) -> SessionFile {
        let metadata = fs::metadata(path).unwrap();
        SessionFile {
            name: path.file_name().unwrap().to_str().unwrap().into(),
            path: path.into(),
            size: metadata.len(),
            modified: std::os::unix::fs::MetadataExt::mtime_nsec(&metadata)
                + std::os::unix::fs::MetadataExt::mtime(&metadata) * 1_000_000_000,
        }
    }

    #[test]
    fn only_what_is_new_is_sent_and_a_file_written_anew_is_seen() {
        let folder = tempfile::tempdir().unwrap();
        let mut home = Log::open(&folder.path().join("home"), ROOM).unwrap();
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
        let mut copy = Copied::open(&folder.path().join("copy"), ROOM).unwrap();
        copy.take(&home.changes(None, 9, usize::MAX).unwrap())
            .unwrap();
        let mut way = Direct {
            copy,
            sent: 0,
            asked: Vec::new(),
        };
        let path = folder.path().join("one.jsonl");
        // No two pieces alike.
        let line = |n: usize| format!("{n:0>99}\n");
        let mut text: Vec<u8> = (0..10_000).flat_map(|n| line(n).into_bytes()).collect();
        fs::write(&path, &text).unwrap();
        let mut files = Files::default();
        let mut send = |files: &mut Files, text: &[u8], sent: usize| {
            way.sent = 0;
            files.send(&mut way, "a", &[file(&path)]).unwrap();
            let mut copied = Vec::new();
            way.copy
                .read_session("a", "one.jsonl", &mut copied)
                .unwrap();
            assert!(copied == text, "the copy is the file");
            assert_eq!(way.sent, sent);
            std::mem::take(&mut way.asked)
        };
        let whole = text.len();
        assert_eq!(send(&mut files, &text, whole).len(), 1 + 4);
        assert_eq!(send(&mut files, &text, 0), [] as [String; 0]);

        // It grew: the new bytes alone, whether this process sent the rest or an earlier one.
        for restarted in [false, true] {
            if restarted {
                files = Files::default();
            }
            text.extend(line(7).into_bytes());
            fs::write(&path, &text).unwrap();
            let asked = send(&mut files, &text, 100);
            assert_eq!(asked.contains(&"log_session_pieces".to_owned()), restarted);
        }

        // A line near its end went, as Claude does with a reply it takes back; then it grew more.
        text.drain(whole - 200..whole - 100);
        text.extend(line(8).repeat(3).into_bytes());
        fs::write(&path, &text).unwrap();
        send(&mut files, &text, text.len() - 3 * PIECE);
        // As long as before, and another.
        text[PIECE + 5] = b'x';
        fs::write(&path, &text).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        send(&mut files, &text, text.len() - PIECE);
        // Shorter, at a piece's end.
        text.truncate(PIECE);
        fs::write(&path, &text).unwrap();
        send(&mut files, &text, 0);
        // Emptied, it is as good as removed.
        fs::write(&path, b"").unwrap();
        send(&mut files, &text, 0);
        files.send(&mut way, "a", &[]).unwrap();
        assert_eq!(way.copy.session_files("a").unwrap().len(), 1);
    }
}
