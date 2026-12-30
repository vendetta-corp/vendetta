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

    /// Lets the copy go, with another in its place.
    fn shut(&mut self) {
        self.copy = Copied::open(&self.folder.path().join("aside"), SMALL).unwrap();
    }

    fn reopen(&mut self, room: Room) {
        self.shut();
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

/// Its home may go away between two pieces: until the last one came, what was whole here stays so.
#[test]
fn a_whole_file_stays_until_its_next_version_is_whole() {
    // Anew from its start, and from its second piece on.
    for (from, new) in [(0, &b"FIRST SECOND more"[..]), (6, b"first SECOND more")] {
        let mut desk = desk();
        desk.put("a", 0, b"first ", None).unwrap();
        desk.put("a", 6, b"second ", Some(1)).unwrap();
        let copied = |size, modified| {
            let name = NAME.into();
            [SessionCopy {
                name,
                size,
                modified,
            }]
        };
        let stays = |desk: &Desk| {
            assert_eq!(desk.copy.session_files("a").unwrap(), copied(13, Some(1)));
            assert_eq!(desk.copy.whole("a").unwrap().files, copied(13, Some(1)));
            assert_eq!(desk.read(), b"first second ");
            let part = desk.copy.session_part("a", NAME, 0, usize::MAX).unwrap();
            assert_eq!(part.unpack().unwrap(), b"first second ");
            let pieces = desk.copy.session_pieces("a", NAME).unwrap();
            assert_eq!(pieces, part.pieces);
        };
        let within = desk.put("a", 3, b"x", None);
        assert!(matches!(within, Err(Error::NotNext)));
        // Its first piece, or the first that differs, and the home is gone.
        let first = &new[from as usize..][..6];
        desk.put("a", from, first, None).unwrap();
        for _ in 0..2 {
            stays(&desk);
            assert_eq!(desk.copy.sent_files("a").unwrap(), copied(from + 6, None));
            let sent = desk.copy.sent_pieces("a", NAME).unwrap();
            assert_eq!(sent.last().unwrap().hash, hash(first));
            assert_eq!(sent.len(), 1 + usize::from(from > 0));
            desk.reopen(SMALL);
        }
        // With no room it neither goes on nor begins anew.
        desk.reopen(Room {
            accept: u64::MAX,
            delete: 0,
        });
        for at in [from + 6, 0] {
            let put = desk.put("a", at, b"x", None);
            assert!(matches!(put, Err(Error::DiskFull)));
        }
        stays(&desk);
        desk.reopen(SMALL);
        // A newer one still takes its place, and then it is whole.
        desk.put("a", from, b"other ", None).unwrap();
        desk.put("a", from, first, None).unwrap();
        stays(&desk);
        assert_eq!(desk.stored("1").len(), 2);
        let rest = &new[from as usize + 6..];
        desk.put("a", from + 6, rest, Some(2)).unwrap();
        for _ in 0..2 {
            assert_eq!(desk.read(), new);
            let now = copied(new.len() as u64, Some(2));
            assert_eq!(desk.copy.session_files("a").unwrap(), now);
            assert_eq!(desk.copy.sent_files("a").unwrap(), now);
            assert_eq!(desk.stored("1").len(), 1);
            desk.reopen(SMALL);
        }
        let of = "SELECT count(DISTINCT session) FROM session_piece";
        let db = &desk.copy.log().db;
        let of: i64 = db.query_row(of, [], |row| row.get(0)).unwrap();
        assert_eq!(of, 1);
    }
}

#[test]
fn a_full_disk_keeps_a_whole_file_from_being_begun_anew() {
    let mut desk = desk();
    desk.put("a", 0, b"first ", None).unwrap();
    desk.put("a", 6, b"second ", Some(1)).unwrap();
    desk.reopen(Room {
        accept: u64::MAX,
        delete: 0,
    });
    for from in [0, 6] {
        let put = desk.put("a", from, b"other", Some(2));
        assert!(matches!(put, Err(Error::DiskFull)));
    }
    assert_eq!(desk.read(), b"first second ");
    assert_eq!(desk.copy.sent_files("a").unwrap()[0].modified, Some(1));
}

#[test]
fn a_version_still_to_come_goes_with_its_chat_and_with_the_one_before_it() {
    let mut desk = desk();
    let folder = desk.folder.path().join("copy/1/sessions");
    for chat in ["a", "b"] {
        desk.put(chat, 0, b"whole", Some(1)).unwrap();
        desk.put(chat, 0, b"half ", None).unwrap();
    }
    assert_eq!(desk.stored("1").len(), 4);
    desk.copy.delete_conversation("echo", "one").unwrap();
    assert_eq!(desk.stored("1").len(), 2);
    // The one before it is lost: its home sends all of it again.
    let before = "SELECT no FROM session WHERE chat = 'b'";
    let before: i64 = (desk.copy.log().db)
        .query_row(before, [], |row| row.get(0))
        .unwrap();
    fs::remove_file(folder.join(before.to_string())).unwrap();
    desk.reopen(SMALL);
    assert_eq!(desk.copy.sent_files("b").unwrap(), []);
    assert_eq!(desk.stored("1"), [] as [Vec<u8>; 0]);
    // It is cut short itself: it goes on from there, and the one before stays.
    desk.put("b", 0, b"whole", Some(1)).unwrap();
    desk.put("b", 0, b"half ", None).unwrap();
    let next = "SELECT no FROM session WHERE chat LIKE 'next:%'";
    let next: i64 = (desk.copy.log().db)
        .query_row(next, [], |row| row.get(0))
        .unwrap();
    fs::write(folder.join(next.to_string()), b"").unwrap();
    desk.reopen(SMALL);
    let there = desk.copy.session_files("b").unwrap();
    assert_eq!(desk.copy.sent_files("b").unwrap(), there);
    assert_eq!((there[0].size, there[0].modified), (5, Some(1)));
    assert_eq!(desk.stored("1").len(), 1);
}

#[test]
fn a_file_that_only_grew_is_appended_to() {
    let mut desk = desk();
    desk.put("a", 0, b"first ", Some(1)).unwrap();
    // Changed while it was read: it is whole as it was.
    desk.copy.put_session("a", NAME, 6, None, None).unwrap();
    assert_eq!(desk.copy.session_files("a").unwrap()[0].modified, Some(1));
    desk.put("a", 6, b"second ", None).unwrap();
    assert_eq!(desk.stored("1").len(), 1);
    assert_eq!(desk.read(), b"first second ");
    desk.put("a", 13, b"third", Some(2)).unwrap();
    assert_eq!(desk.stored("1").len(), 1);
    // Shorter, it is whole at once.
    desk.copy.put_session("a", NAME, 6, None, Some(3)).unwrap();
    assert_eq!(desk.stored("1").len(), 1);
    assert_eq!(desk.read(), b"first ");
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

/// A coordinator set back to a version without session files deletes a chat and leaves its files.
#[test]
fn what_an_earlier_version_left_in_an_earlier_copy_goes_at_the_next_opening() {
    let mut desk = desk();
    desk.put("a", 0, b"goes", Some(1)).unwrap();
    desk.put("b", 0, b"stays", Some(1)).unwrap();
    desk.copy.begin_anew().unwrap();
    desk.shut();
    let lost = desk.folder.path().join("copy/1");
    let earlier = || Log::open(&lost, SMALL).unwrap();
    earlier().delete_chat("a").unwrap();
    assert_eq!(desk.stored("1").len(), 2);
    desk.copy = Copied::open(&desk.folder.path().join("copy"), SMALL).unwrap();
    assert_eq!(desk.stored("1").len(), 1);
}

/// Reading writes nothing in a copy made before session files, as on a full disk; deleting does.
#[test]
fn an_earlier_copy_gets_its_tables_when_a_chat_is_deleted() {
    let mut desk = desk();
    desk.copy.begin_anew().unwrap();
    desk.shut();
    let lost = desk.folder.path().join("copy/1");
    let drop = "DROP TABLE session; DROP TABLE session_piece";
    let earlier = || Log::open(&lost, SMALL).unwrap();
    earlier().db.execute_batch(drop).unwrap();
    desk.copy = Copied::open(&desk.folder.path().join("copy"), SMALL).unwrap();
    assert_eq!(desk.copy.kept().unwrap().len(), 2);
    desk.shut();
    assert!(earlier().db.prepare("SELECT 1 FROM session").is_err());
    desk.copy = Copied::open(&desk.folder.path().join("copy"), SMALL).unwrap();
    desk.copy.delete_conversation("echo", "one").unwrap();
    assert_eq!(desk.copy.kept().unwrap().len(), 1);
}

#[test]
fn what_is_missing_of_a_stored_file_is_asked_for_again() {
    let mut desk = desk();
    let put_all = |desk: &mut Desk| {
        desk.put("a", 0, b"first ", None).unwrap();
        desk.put("a", 6, b"second ", None).unwrap();
        desk.put("a", 13, b"third", Some(7)).unwrap();
        desk.put("b", 0, b"whole", Some(1)).unwrap();
    };
    put_all(&mut desk);
    let folder = desk.folder.path().join("copy/1/sessions");
    let cut_short = |by: u64| {
        let one = (fs::read_dir(&folder).unwrap().flatten())
            .find(|file| file.file_name() == "1")
            .unwrap();
        let file = fs::File::options().write(true).open(one.path()).unwrap();
        file.set_len(file.metadata().unwrap().len() - by).unwrap();
    };
    // A byte too short: open, it takes nothing after it; opened again, the last piece is missing.
    cut_short(1);
    for from in [6, 18] {
        let put = desk.put("a", from, b"more", None);
        assert!(matches!(put, Err(Error::Damaged)));
    }
    desk.reopen(SMALL);
    assert_eq!(desk.copy.short, 1);
    let file = &desk.copy.session_files("a").unwrap()[0];
    assert_eq!((file.size, file.modified), (13, None));
    assert_eq!(desk.read(), b"first second ");
    let whole = &desk.copy.session_files("b").unwrap()[0];
    assert_eq!((whole.size, whole.modified), (5, Some(1)));
    desk.put("a", 13, b"third", Some(7)).unwrap();
    assert_eq!(desk.read(), b"first second third");
    desk.reopen(SMALL);
    assert_eq!(desk.copy.short, 0);

    // One is gone, then the whole folder.
    fs::remove_file(folder.join("1")).unwrap();
    desk.reopen(SMALL);
    assert_eq!(desk.copy.session_files("a").unwrap(), []);
    assert_eq!(desk.copy.session_files("b").unwrap().len(), 1);
    fs::remove_dir_all(&folder).unwrap();
    let put = desk.put("b", 5, b"more", None);
    assert!(matches!(put, Err(Error::Damaged)));
    desk.reopen(SMALL);
    assert_eq!(desk.copy.session_files("b").unwrap(), []);
    let put = desk.put("b", 5, b"more", None);
    assert!(matches!(put, Err(Error::NotNext)));
    put_all(&mut desk);
    assert_eq!(desk.read(), b"first second third");
}

/// An older packed file under a newer database: its bytes are not what the rows say.
#[test]
fn an_older_file_put_back_keeps_only_what_is_still_right() {
    for (same, left) in [(true, &b"first "[..]), (false, b"")] {
        let mut desk = desk();
        let file = desk.folder.path().join("copy/1/sessions/1");
        let first: &[u8] = if same { b"first " } else { b"FIRST " };
        desk.put("a", 0, first, None).unwrap();
        desk.put("a", 6, b"older ", None).unwrap();
        let older = fs::read(&file).unwrap();
        // Written anew since, and longer.
        let from = if same { 6 } else { 0 };
        for (start, bytes) in [(0, &b"first "[..]), (6, b"newer "), (12, b"last")] {
            if start >= from {
                desk.put("a", start, bytes, None).unwrap();
            }
        }
        fs::write(&file, older).unwrap();
        desk.reopen(SMALL);
        assert_eq!(desk.copy.short, 1);
        let files = desk.copy.session_files("a").unwrap();
        assert_eq!(files.len(), usize::from(same));
        if same {
            assert_eq!(desk.read(), left);
        }
        desk.put("a", left.len() as u64, b"again", Some(2)).unwrap();
        assert_eq!(desk.read(), [left, b"again"].concat());
    }
}

#[test]
fn a_shared_folder_goes_with_the_last_chat_that_names_it() {
    let mut desk = desk();
    let of = |chat, folder| Owner {
        chat,
        folder: Some(folder),
    };
    let put = |desk: &mut Desk, owner, name| {
        let packed = pack(b"kept").unwrap();
        let piece = NewPiece {
            hash: &hash(b"kept"),
            packed: &packed,
        };
        (desk.copy).put_session(owner, name, 0, Some(&piece), Some(1))
    };
    let names = |desk: &Desk, owner| {
        let files = desk.copy.session_files(owner).unwrap();
        files.into_iter().map(|file| file.name).collect::<Vec<_>>()
    };
    let refused = put(&mut desk, of("a", "/one"), "x");
    assert!(matches!(refused, Err(Error::NotNext)));
    for chat in ["a", "b"] {
        desk.copy.share_folder(chat, "/one").unwrap();
    }
    for name in ["x", "y", "z"] {
        put(&mut desk, of("a", "/one"), name).unwrap();
    }
    desk.put("a", 0, b"its own", Some(1)).unwrap();
    assert_eq!(names(&desk, of("b", "/one")), ["x", "y", "z"]);
    let kept = ["x".to_owned(), "y".to_owned()];
    desk.copy.keep_shared("b", "/one", &kept).unwrap();
    assert_eq!(names(&desk, of("a", "/one")), ["x", "y"]);
    assert_eq!(desk.stored("1").len(), 3);
    desk.reopen(SMALL);
    let mut bytes = Vec::new();
    let read = desk.copy.read_session(of("b", "/one"), "y", &mut bytes);
    read.unwrap();
    assert_eq!(bytes, b"kept");

    // One chat is deleted, then the other goes on elsewhere.
    desk.copy.delete_conversation("echo", "one").unwrap();
    assert_eq!(desk.stored("1").len(), 2);
    desk.copy.share_folder("b", "/two").unwrap();
    assert_eq!(names(&desk, of("b", "/one")), [] as [&str; 0]);
    desk.reopen(SMALL);
    assert_eq!(desk.stored("1"), [] as [Vec<u8>; 0]);
}

#[test]
fn files_leave_the_last_room_to_the_messages() {
    let mut desk = desk();
    let disk = rustix::fs::statvfs(desk.folder.path()).unwrap();
    let free = disk.f_bavail * disk.f_frsize;
    desk.reopen(Room {
        accept: free / 4 * 3,
        delete: 0,
    });
    let put = desk.put("a", 0, b"x", None);
    assert!(matches!(put, Err(Error::DiskFull)));
    assert!(!desk.copy.answer().unwrap().full);
}

#[test]
fn what_the_transcript_lacks_is_told_by_the_log() {
    let folder = tempfile::tempdir().unwrap();
    let mut home = Log::open(&folder.path().join("home"), SMALL).unwrap();
    home.put_chat(&Chat {
        conversation: Some("one".into()),
        ..chat("a")
    })
    .unwrap();
    let id = |n: usize| format!("record-{n:04}");
    let kind = |n: usize| [Kind::Message, Kind::Reply][n % 2];
    let said: Vec<Entry> = (0..6).map(|n| entry(&id(n), kind(n))).collect();
    home.append("a", &said, None).unwrap();
    let mut copy = Copied::open(&folder.path().join("copy"), SMALL).unwrap();
    copy.take(&home.changes(None, 99, usize::MAX).unwrap())
        .unwrap();
    let mut desk = Desk { folder, copy };
    let missing = |desk: &Desk| desk.copy.whole("a").unwrap().missing;
    // Nothing is there of it.
    assert_eq!(missing(&desk), None);
    let line = |n: usize| format!("{{\"uuid\":\"{}\"}}\n", id(n)).into_bytes();
    // A record that names none, one cut by the end of a piece, and much after it.
    let head = [b"{\"uuid\":\"record-0005x\"}\n".to_vec(), line(2)].concat();
    let cut = line(3);
    desk.put("a", 0, &[&head[..], &cut[..14]].concat(), None)
        .unwrap();
    let at = (head.len() + 14) as u64;
    desk.put("a", at, &cut[14..], Some(1)).unwrap();
    assert_eq!(missing(&desk), Some(vec![5, 6]));
    let mut end = at + cut.len() as u64 - 14;
    for text in [vec![b'"'; 1000], line(5), vec![b'x'; 1000]] {
        desk.put("a", end, &text, Some(2)).unwrap();
        end += text.len() as u64;
        let there = missing(&desk).unwrap();
        assert!(there == [5, 6] || there.is_empty());
    }
    assert_eq!(missing(&desk), Some(Vec::new()));
    // Written anew with none of them.
    desk.put("a", 0, b"other", Some(3)).unwrap();
    assert_eq!(missing(&desk), None);
}

/// The log of chat `a`, whose rows have these ids, or none; and its transcript as `lines` are.
fn said(ids: &[Option<&str>], lines: &str) -> Whole {
    said_with(ids, lines, |_| {})
}

fn said_with(ids: &[Option<&str>], lines: &str, then: impl FnOnce(&mut Desk)) -> Whole {
    let folder = tempfile::tempdir().unwrap();
    let mut home = Log::open(&folder.path().join("home"), SMALL).unwrap();
    home.put_chat(&Chat {
        conversation: Some("one".into()),
        ..chat("a")
    })
    .unwrap();
    for (n, id) in ids.iter().enumerate() {
        let kind = [Kind::Message, Kind::Reply][n % 2];
        let said = entry(id.unwrap_or(&format!("none-{n}")), kind);
        home.append("a", &[said], None).unwrap();
    }
    let mut copy = Copied::open(&folder.path().join("copy"), SMALL).unwrap();
    copy.take(&home.changes(None, 99, usize::MAX).unwrap())
        .unwrap();
    for (n, _) in (1..).zip(ids).filter(|(_, id)| id.is_none()) {
        let gone = "UPDATE row SET source = NULL, part = NULL WHERE n = ?1";
        assert_eq!(copy.log().db.execute(gone, [n]).unwrap(), 1);
    }
    let mut desk = Desk { folder, copy };
    desk.put("a", 0, lines.as_bytes(), Some(1)).unwrap();
    then(&mut desk);
    desk.copy.whole("a").unwrap()
}

#[test]
fn a_message_never_read_back_is_missing() {
    let ids = [Some("record-0"), Some("record-1"), None, Some("record-3")];
    let line = |n: usize| format!("{{\"uuid\":\"record-{n}\"}}\n");
    let missing = |lines: &str| said(&ids, lines).missing;
    assert_eq!(missing(&(line(0) + &line(1))), Some(vec![3, 4]));
    assert_eq!(
        said(&ids[..3], &(line(0) + &line(1))).missing,
        Some(vec![3])
    );
    // Before what is there, it is as its harness has it.
    assert_eq!(missing(&(line(1) + &line(3))), Some(Vec::new()));
    assert_eq!(said(&[None], "{}").missing, None);
}

#[test]
fn a_record_is_there_by_its_own_id_alone() {
    let ids = [Some("record-0"), Some("record-1")];
    let missing = |line: &str| said(&ids, &format!("{{\"id\": \"record-0\"}}\n{line}")).missing;
    for other in [
        r#"{"type":"file-history-snapshot","messageId":"record-1","snapshot":{"messageId":"record-1"}}"#,
        r#"{"parentUuid":"record-1"}"#,
        r#"["record-1"]"#,
        r#"{"text":"{\"uuid\":\"record-1\"}"}"#,
    ] {
        assert_eq!(missing(other), Some(vec![2]), "{other}");
    }
    for own in [
        r#"{"uuid":"record-1"}"#,
        r#"{"payload":{"id": "record-1"}}"#,
    ] {
        assert_eq!(missing(own), Some(Vec::new()), "{own}");
    }
}

#[test]
fn an_id_no_transcript_has_can_t_be_looked_for() {
    let made_up = "codex-line-0000000000000010-00000000deadbeef";
    assert!(is_made_up(made_up) && !is_made_up("record-line-1-2"));
    let line = "{\"uuid\":\"record-0\"}";
    let missing = |ids: &[Option<&str>]| said(ids, line).missing;
    assert_eq!(missing(&[Some("record-0"), Some(made_up)]), None);
    assert_eq!(missing(&[Some(made_up)]), None);
    // Before the last one that is there it says nothing.
    assert_eq!(
        missing(&[Some(made_up), Some("record-0")]),
        Some(Vec::new())
    );
}

#[test]
fn a_copy_is_whole_only_when_its_home_left_nothing_out() {
    let mut desk = desk();
    desk.put("a", 0, b"one", Some(1)).unwrap();
    let whole = |desk: &Desk| desk.copy.whole("a").unwrap();
    // Nobody said: an older worker does not.
    assert_eq!(whole(&desk).left_out, None);
    assert!(!whole(&desk).is_whole());
    assert_eq!(whole(&desk).standing(), Standing::Unclear);
    desk.copy.looked("a", 1, 0, &GoesOn::default()).unwrap();
    assert!(whole(&desk).is_whole(), "{:?}", whole(&desk));
    assert_eq!(whole(&desk).standing(), Standing::Whole);
    desk.copy.looked("a", 3, 1, &GoesOn::default()).unwrap();
    // It knows of one alone; another went from here since.
    assert_eq!(whole(&desk).left_out, Some(2));
    desk.copy.looked("a", 1, 1, &GoesOn::default()).unwrap();
    assert_eq!(whole(&desk).left_out, Some(1));
    // What a file ends with is still to come.
    desk.copy.looked("a", 1, 0, &GoesOn::default()).unwrap();
    desk.put("a", 3, b"more", None).unwrap();
    assert!(!whole(&desk).is_whole());
    let lacks = |files, messages, all| Standing::Lacks {
        files,
        messages,
        all,
    };
    assert_eq!(whole(&desk).standing(), lacks(1, 0, true));
    let short = Whole {
        left_out: None,
        missing: Some(vec![7, 8]),
        ..Default::default()
    };
    assert_eq!(short.standing(), lacks(0, 2, false));
    assert!(desk.copy.looked("none", 1, 0, &GoesOn::default()).is_err());
}

#[test]
fn what_a_chat_goes_on_from_says_which_messages_it_lacks() {
    let mut whole = said(&[Some("first-one"), None, Some("third-one")], "x");
    // No transcript here has any of them.
    assert_eq!(whole.missing, None);
    whole = said_with(&[Some("first-one"), None, Some("third-one")], "x", |desk| {
        assert_eq!(desk.copy.log().last_written("a").unwrap(), 3);
        let state = Some(serde_json::json!({"name": "it.db"}));
        for said in [Some(1), None] {
            // Said again without a number, it is still the one from before.
            let goes_on = GoesOn {
                state: state.clone(),
                said,
            };
            desk.copy.looked("a", 1, 0, &goes_on).unwrap();
        }
    });
    assert_eq!(whole.missing, Some(vec![2, 3]));
    assert_eq!(whole.state.unwrap()["name"], "it.db");
}

#[test]
fn a_file_is_given_out_from_any_pieces_start() {
    let mut desk = desk();
    let texts = [&b"first "[..], b"second ", b"third"];
    let mut starts = vec![0];
    for text in texts {
        let from = *starts.last().unwrap();
        desk.put("a", from, text, Some(1)).unwrap();
        starts.push(from + text.len() as u64);
    }
    let part = |from, most| desk.copy.session_part("a", NAME, from, most);
    for (n, from) in starts.iter().enumerate() {
        for (most, pieces) in [(usize::MAX, 3 - n), (0, (3 - n).min(1))] {
            let part = part(*from, most).unwrap();
            assert_eq!(part.pieces.len(), pieces);
            assert_eq!(part.unpack().unwrap(), texts[n..n + pieces].concat());
        }
    }
    assert!(matches!(part(1, 9), Err(Error::NotNext)));
    // Anything but those pieces is none.
    let whole = part(0, usize::MAX).unwrap();
    let mut fewer = whole.clone();
    fewer.pieces.pop();
    let mut other = whole;
    other.pieces.swap(0, 1);
    assert!(fewer.unpack().is_none() && other.unpack().is_none());
}
