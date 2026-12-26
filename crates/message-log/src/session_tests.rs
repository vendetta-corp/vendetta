//! Session files in a copy: grown, written anew, cut short, and gone with their chat.

use crate::{sessions::*, tests::*, *};
use std::{fs, path::Path};

const NAME: &str = "projects/p/one.jsonl";

struct Desk {
    folder: tempfile::TempDir,
    copy: Copied,
}

fn desk() -> Desk {
    let folder = tempfile::tempdir().unwrap();
    let mut home = Log::open(&folder.path().join("home"), SMALL).unwrap();
    for (id, conversation) in [("a", "one"), ("b", "two")] {
        let conversation = Some(conversation.into());
        home.put_chat(&Chat {
            conversation,
            ..chat(id)
        })
        .unwrap();
    }
    let mut copy = Copied::open(&folder.path().join("copy"), SMALL).unwrap();
    copy.take(&home.changes(None, 9, usize::MAX).unwrap())
        .unwrap();
    Desk { folder, copy }
}

impl Desk {
    fn put(&mut self, chat: &str, from: u64, bytes: &[u8], modified: Option<i64>) -> Result<()> {
        let packed = pack(bytes).unwrap();
        let piece = NewPiece {
            hash: &hash(bytes),
            packed: &packed,
        };
        let copy = &mut self.copy;
        copy.put_session(chat, NAME, from, Some(&piece), modified)
    }

    fn read(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.copy.read_session("a", NAME, &mut bytes).unwrap();
        bytes
    }

    fn reopen(&mut self, room: Room) {
        self.copy = Copied::open(&self.folder.path().join("aside"), SMALL).unwrap();
        self.copy = Copied::open(&self.folder.path().join("copy"), room).unwrap();
    }

    fn stored(&self, copy: &str) -> Vec<Vec<u8>> {
        let folder = self.folder.path().join("copy").join(copy).join("sessions");
        read_all(&folder)
    }
}

fn read_all(folder: &Path) -> Vec<Vec<u8>> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files.map(|file| fs::read(file.path()).unwrap()).collect()
}

#[test]
fn a_file_grows_is_cut_and_written_anew_at_its_pieces() {
    let mut desk = desk();
    desk.put("a", 0, b"first ", None).unwrap();
    // The same again is not next, nor is one past the end, nor one within a piece.
    for from in [3, 7] {
        let put = desk.put("a", from, b"x", None);
        assert!(matches!(put, Err(Error::NotNext)));
    }
    desk.put("a", 6, b"second ", None).unwrap();
    assert_eq!(
        desk.copy.session_files("a").unwrap(),
        [SessionCopy {
            name: NAME.into(),
            size: 13,
            modified: None
        }]
    );
    desk.reopen(SMALL);
    desk.put("a", 13, b"third", Some(7)).unwrap();
    assert_eq!(desk.read(), b"first second third");
    // What is stored unpacks as it is, with nothing of Vendetta's.
    let stored = desk.stored("1");
    let mut whole = Vec::new();
    let mut unpacked = flate2::read::MultiGzDecoder::new(&stored[0][..]);
    std::io::Read::read_to_end(&mut unpacked, &mut whole).unwrap();
    assert_eq!(whole, b"first second third");

    // Anew from the second piece on; then only shorter.
    desk.put("a", 6, b"other", Some(8)).unwrap();
    assert_eq!(desk.read(), b"first other");
    desk.reopen(SMALL);
    assert_eq!(desk.read(), b"first other");
    desk.copy.put_session("a", NAME, 6, None, Some(9)).unwrap();
    assert_eq!(desk.read(), b"first ");
    let pieces = desk.copy.session_pieces("a", NAME).unwrap();
    assert_eq!(
        pieces,
        [Piece {
            size: 6,
            hash: hash(b"first ")
        }]
    );
    assert_eq!(desk.copy.session_files("a").unwrap()[0].modified, Some(9));
}

#[test]
fn a_piece_that_is_not_what_it_says_is_not_taken() {
    let mut desk = desk();
    let zeros = vec![0; PIECE * 40];
    for (packed, of) in [
        (pack(b"other").unwrap(), hash(b"words")),
        (b"no gzip".to_vec(), hash(b"no gzip")),
        // Small packed, and more than a piece.
        (pack(&zeros).unwrap(), hash(&zeros)),
    ] {
        let piece = NewPiece {
            hash: &of,
            packed: &packed,
        };
        let put = desk.copy.put_session("a", NAME, 0, Some(&piece), None);
        assert!(matches!(put, Err(Error::NotNext)));
    }
    assert_eq!(desk.copy.session_files("a").unwrap(), []);
    let unknown = desk.put("nobody's", 0, b"x", None);
    assert!(matches!(unknown, Err(Error::NoChat)));
}

#[test]
fn a_chat_s_files_go_with_it_from_every_copy_and_on_a_full_disk() {
    let mut desk = desk();
    desk.put("a", 0, b"goes", Some(1)).unwrap();
    desk.put("b", 0, b"stays", Some(1)).unwrap();
    // Under a new id, once its home lost its log.
    desk.copy.begin_anew().unwrap();
    assert_eq!(desk.stored("1").len(), 2);
    let mut home = Log::open(&desk.folder.path().join("new"), SMALL).unwrap();
    home.put_chat(&Chat {
        conversation: Some("one".into()),
        ..chat("a2")
    })
    .unwrap();
    let all = home.changes(None, 9, usize::MAX).unwrap();
    desk.copy.take(&all).unwrap();
    desk.put("a2", 0, b"goes too", Some(1)).unwrap();

    desk.reopen(Room {
        accept: u64::MAX,
        delete: 0,
    });
    let full = desk.put("a2", 8, b"more", None);
    assert!(matches!(full, Err(Error::DiskFull)));
    home.delete_chat("a2").unwrap();
    desk.copy.delete(&home.gone(0, 9).unwrap()).unwrap();
    assert_eq!(desk.stored("2"), [] as [Vec<u8>; 0]);
    assert_eq!(desk.stored("1").len(), 1);
    let gone = desk.put("a2", 0, b"late", None);
    assert!(matches!(gone, Err(Error::Gone)));

    // What a power cut left behind goes at the next opening.
    let left = desk.folder.path().join("copy/2/sessions/77");
    fs::write(&left, b"left").unwrap();
    desk.reopen(SMALL);
    assert!(!left.exists());
}
