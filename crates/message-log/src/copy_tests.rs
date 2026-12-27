//! A copy of another computer's log: what follows on, what is refused, and what deleting leaves.

use crate::{tests::*, *};
use std::fs;

pub(crate) struct Pair {
    folder: tempfile::TempDir,
    pub(crate) home: Log,
    pub(crate) copy: Copied,
}

pub(crate) fn pair() -> Pair {
    let folder = tempfile::tempdir().unwrap();
    let mut home = Log::open(&folder.path().join("home"), SMALL).unwrap();
    home.put_chat(&named("a", "one")).unwrap();
    let copy = Copied::open(&folder.path().join("copy"), SMALL).unwrap();
    Pair { folder, home, copy }
}

/// A chat of conversation `conversation`.
pub(crate) fn named(id: &str, conversation: &str) -> Chat {
    Chat {
        conversation: Some(conversation.into()),
        ..chat(id)
    }
}

pub(crate) fn say(log: &mut Log, chat: &str, what: &str) {
    log.append(chat, &[entry(what, Kind::Reply)], None).unwrap();
}

impl Pair {
    /// Copies in batches of `limit` changes, `batches` of them at most.
    pub(crate) fn copy(&mut self, limit: usize, batches: usize) {
        for _ in 0..batches {
            let at = self.copy.stands().unwrap();
            let step = self.home.changes(at.as_ref(), limit, usize::MAX).unwrap();
            self.copy.take(&step).unwrap();
            if !step.more {
                break;
            }
        }
    }

    /// The deleted chats it says its home may still have.
    fn unsaid(&mut self) -> Vec<String> {
        let gone = self.copy.answer().unwrap().gone;
        gone.into_iter().map(|gone| gone.chat).collect()
    }

    fn same(&self) {
        assert_eq!(whole(self.copy.log()), whole(&self.home));
    }

    fn reopen(&mut self) {
        let other = tempfile::tempdir().unwrap();
        self.copy = Copied::open(other.path(), SMALL).unwrap();
        self.copy = Copied::open(&self.folder.path().join("copy"), SMALL).unwrap();
    }

    pub(crate) fn reopen_home(&mut self) {
        let other = tempfile::tempdir().unwrap();
        self.home = Log::open(other.path(), SMALL).unwrap();
        self.home = Log::open(&self.folder.path().join("home"), SMALL).unwrap();
    }

    pub(crate) fn copy_deleted(&self, words: &str) {
        let copy = self.folder.path().join("copy");
        assert_eq!(holding(&copy, words), [] as [std::path::PathBuf; 0]);
    }

    fn deleted(&self, words: &str) {
        for part in ["home", "copy"] {
            assert_eq!(
                holding(&self.folder.path().join(part), words),
                [] as [std::path::PathBuf; 0]
            );
        }
    }
}

/// All chats, each with all its rows.
fn whole(log: &Log) -> Vec<(Chat, Vec<Row>, Vec<Row>)> {
    let mut chats = log.chats().unwrap();
    chats.sort_by(|one, other| one.id.cmp(&other.id));
    let all = chats.into_iter().map(|chat| {
        let page = log.page(&chat.id, None, 1000).unwrap();
        (chat, page.rows, page.waiting)
    });
    all.collect()
}

/// As every copy was made before its place named the openings before it.
#[test]
fn a_copy_of_an_earlier_version_is_read_and_goes_on() {
    let mut pair = pair();
    say(&mut pair.home, "a", "before");
    pair.copy(100, 1);
    for (begun, rows) in [(true, 1), (false, 2)] {
        let old = "CREATE TABLE old AS SELECT epoch, rev, seen FROM copied; DROP TABLE copied;
             CREATE TABLE copied (epoch TEXT NOT NULL, rev INTEGER NOT NULL, seen INTEGER NOT NULL);";
        pair.copy.now.db.execute_batch(old).unwrap();
        if begun {
            let place = "INSERT INTO copied SELECT * FROM old";
            pair.copy.now.db.execute_batch(place).unwrap();
        }
        pair.copy.now.db.execute_batch("DROP TABLE old").unwrap();
        pair.reopen();
        assert_eq!(pair.copy.position().unwrap().is_some(), begun);
        assert_eq!(pair.copy.answer().unwrap().at.is_some(), begun);
        let page = pair.copy.log().read_page("a", None, 9, 9000);
        assert_eq!(page.unwrap().rows.len(), rows);
        if begun {
            say(&mut pair.home, "a", "after");
            pair.copy(100, 1);
            pair.same();
        }
    }
}

/// The coordinator, or the computer alone, goes back to a version whose places named no openings before
/// them. Its statements are as they were there.
#[test]
fn a_copy_made_now_goes_on_in_an_earlier_version_and_back() {
    let mut pair = pair();
    pair.reopen_home();
    say(&mut pair.home, "a", "one");
    pair.copy(100, 1);
    let named = |copy: &Copied| copy.stands().unwrap().unwrap().before.len();
    assert!(named(&pair.copy) > 0);

    // The coordinator: it opens, reads and writes the copy.
    say(&mut pair.home, "a", "two");
    let at = pair.copy.stands().unwrap().unwrap();
    let old = &pair.copy.now.db;
    old.execute_batch(
        "CREATE TABLE IF NOT EXISTS copied (
             epoch TEXT NOT NULL,
             rev   INTEGER NOT NULL,
             seen  INTEGER NOT NULL
         );",
    )
    .unwrap();
    let place: (String, i64, i64) = old
        .query_row("SELECT epoch, rev, seen FROM copied", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(place, (at.epoch, at.rev, at.seen));
    old.execute("DELETE FROM copied", []).unwrap();
    old.execute(
        "INSERT INTO copied (epoch, rev, seen) VALUES (?1, ?2, ?3)",
        place,
    )
    .unwrap();
    pair.reopen();
    assert_eq!(named(&pair.copy), 0);
    pair.copy(100, 1);
    pair.same();
    assert!(named(&pair.copy) > 0);

    // The computer: its places come back without them.
    say(&mut pair.home, "a", "three");
    let at = pair.copy.stands().unwrap();
    let mut changes = pair.home.changes(at.as_ref(), 100, 9000).unwrap();
    changes.from.as_mut().unwrap().before.clear();
    changes.to.before.clear();
    pair.copy.take(&changes).unwrap();
    pair.same();
    assert_eq!(named(&pair.copy), 0);
    // It is another place all the same when any of the rest differs.
    assert!(matches!(pair.copy.take(&changes), Err(Error::NotNext)));
}

#[test]
fn a_conversation_whose_home_is_gone_goes_from_every_copy() {
    let mut pair = pair();
    say(&mut pair.home, "a", "words of one");
    pair.home.put_chat(&named("b", "two")).unwrap();
    say(&mut pair.home, "b", "words of two");
    pair.copy(100, usize::MAX);
    // An earlier copy has it too.
    pair.copy.begin_anew().unwrap();
    pair.copy(100, usize::MAX);
    pair.copy.delete_conversation("echo", "one").unwrap();
    pair.copy.delete_conversation("echo", "never-here").unwrap();
    pair.reopen();
    let copy = pair.folder.path().join("copy");
    assert_eq!(
        holding(&copy, "words of one"),
        [] as [std::path::PathBuf; 0]
    );
    assert!(!holding(&copy, "words of two").is_empty());
}

#[test]
fn a_copy_goes_on_from_where_it_stands() {
    let mut pair = pair();
    pair.home.put_chat(&named("b", "two")).unwrap();
    for n in 0..7 {
        say(&mut pair.home, ["a", "b"][n % 2], &format!("row {n}"));
    }
    let key = pair.home.accept("a", &message("sent")).unwrap().key;
    // Described again: its rows come before that change.
    pair.home
        .put_chat(&Chat {
            muted: true,
            ..named("a", "one")
        })
        .unwrap();
    pair.copy(2, 2);
    // It changes on both sides of the place reached, and the copy is opened again.
    pair.home.settle("a", key, State::Given, None).unwrap();
    pair.home.settle("a", key, State::Refused, None).unwrap();
    pair.home.erase("a", 1).unwrap();
    pair.reopen();
    pair.copy(3, usize::MAX);
    pair.same();
    let at = pair.copy.stands().unwrap();
    assert_eq!(at, Some(pair.home.position().unwrap()));

    // The same batch again, as after an answer that was lost, and one that leaves some out.
    let again = pair.home.changes(None, 3, usize::MAX).unwrap();
    assert!(matches!(pair.copy.take(&again), Err(Error::NotNext)));
    say(&mut pair.home, "a", "more");
    let ahead = pair.home.position().unwrap();
    say(&mut pair.home, "a", "and more");
    let ahead = pair.home.changes(Some(&ahead), 3, usize::MAX).unwrap();
    assert!(matches!(pair.copy.take(&ahead), Err(Error::NotNext)));
    assert_eq!(pair.copy.stands().unwrap(), at);
    pair.copy(1, usize::MAX);
    pair.same();
}

#[test]
fn rows_put_in_order_move_in_the_copy_too() {
    let mut pair = pair();
    for what in ["one", "two", "four", "other", "three"] {
        say(&mut pair.home, "a", what);
    }
    pair.copy(100, 9);
    let order = ["one", "two", "three", "four"].map(|what| entry(what, Kind::Reply).source);
    let read_to = ReadTo { offset: 9, mark: 9 };
    pair.home
        .put_in_order("a", &order, ("file", read_to))
        .unwrap();
    let rows = whole(&pair.home).remove(0).1;
    let places: Vec<_> = rows.iter().map(|row| (row.n, row.key)).collect();
    // One the file does not name stays behind the one it followed.
    let expected = [(1, 1), (2, 2), (3, 5), (4, 3), (5, 4)];
    assert_eq!(places, expected.map(|(n, key)| (Some(n), key)));
    assert_eq!(pair.home.read_to("a", "file").unwrap(), read_to);
    // One change at a time, and cut short between them.
    pair.copy(1, 1);
    pair.reopen();
    pair.copy(1, 99);
    pair.same();
    let at = pair.home.position().unwrap();
    pair.home
        .put_in_order("a", &order, ("file", read_to))
        .unwrap();
    assert_eq!(pair.home.position().unwrap(), at);
}

#[test]
fn a_batch_ends_where_its_rows_say_enough() {
    let mut pair = pair();
    for n in 0..5 {
        say(&mut pair.home, "a", &format!("{n}").repeat(1000));
    }
    pair.home.delete_conversation("echo", "never had").unwrap();
    let (mut at, mut sizes) = (None, Vec::new());
    loop {
        let step = pair.home.changes(at.as_ref(), 100, 1500).unwrap();
        sizes.push(step.changes.len());
        pair.copy.take(&step).unwrap();
        at = Some(step.to);
        if !step.more {
            break;
        }
    }
    assert_eq!(sizes, [3, 2, 2]);
    pair.same();
    assert!(pair.copy.log().was_deleted("echo", "never had").unwrap());
}

#[test]
fn a_backup_put_back_during_the_first_copy_is_noticed() {
    let mut pair = pair();
    for n in 0..4 {
        say(&mut pair.home, "a", &format!("row {n}"));
    }
    let Pair {
        folder,
        home,
        mut copy,
    } = pair;
    let path = folder.path().join("home/log.db");
    drop(home);
    let old = fs::read(&path).unwrap();
    let open = || Log::open(&folder.path().join("home"), SMALL).unwrap();
    let mut home = open();
    // The first row is passed over, since it changed; the older log has it unchanged, and early.
    home.erase("a", 1).unwrap();
    copy.take(&home.changes(None, 2, usize::MAX).unwrap())
        .unwrap();
    drop(home);
    fs::write(&path, old).unwrap();
    let mut home = open();
    let at = copy.stands().unwrap();
    let elsewhere = home.changes(at.as_ref(), 9, usize::MAX);
    assert!(matches!(elsewhere, Err(Error::Elsewhere(_))));
    say(&mut home, "a", "other");
    let elsewhere = home.changes(at.as_ref(), 9, usize::MAX);
    assert!(matches!(elsewhere, Err(Error::Elsewhere(_))));
}

#[test]
fn a_new_log_leaves_the_earlier_copy_and_what_was_deleted() {
    let mut pair = pair();
    for (id, conversation) in [("b", "two"), ("c", "three")] {
        pair.home.put_chat(&named(id, conversation)).unwrap();
        say(&mut pair.home, id, &format!("{conversation}-{WORDS}"));
    }
    pair.home.delete_chat("a").unwrap();
    pair.copy(9, usize::MAX);
    let kept = whole(pair.copy.log());

    // Its disk is lost: the conversations are read in under new ids, and one of the old turns up.
    pair.home = Log::open(&pair.folder.path().join("new"), SMALL).unwrap();
    pair.home.put_chat(&named("a", "one")).unwrap();
    say(&mut pair.home, "a", "back");
    pair.home.put_chat(&named("b2", "two")).unwrap();
    say(&mut pair.home, "b2", "read again");
    pair.copy.begin_anew().unwrap();
    assert_eq!(pair.copy.stands().unwrap(), None);
    pair.copy(9, usize::MAX);
    assert_eq!(pair.unsaid(), ["a"]);
    let ids = |log: &Log| -> Vec<String> {
        let chats = log.chats().unwrap().into_iter();
        chats.map(|chat| chat.id).collect()
    };
    assert_eq!(ids(pair.copy.log()), ["b2"]);
    let earlier = pair.folder.path().join("copy/1");
    assert_eq!(whole(&Log::open(&earlier, SMALL).unwrap()), kept);

    // A chat goes from the earlier copy too, by its conversation, whether the new log had it or not.
    pair.home.delete_chat("b2").unwrap();
    pair.copy(9, usize::MAX);
    assert_eq!(ids(&Log::open(&earlier, SMALL).unwrap()), ["c"]);
    pair.home.delete_conversation("echo", "three").unwrap();
    pair.copy(9, usize::MAX);
    assert_eq!(ids(&Log::open(&earlier, SMALL).unwrap()), [] as [&str; 0]);
    pair.reopen();
    assert_eq!(ids(pair.copy.log()), [] as [&str; 0]);
    assert_eq!(holding(&pair.folder.path().join("copy"), WORDS).len(), 0);
}

/// A deletion an older log says again leaves what its owner said since they resumed the
/// conversation, which only the earlier copy still has; deleting the conversation anew does not.
#[test]
fn a_resumed_chat_outlives_a_backup_put_back() {
    let mut pair = pair();
    pair.home.delete_chat("a").unwrap();
    let (home, aside) = (
        pair.folder.path().join("home"),
        pair.folder.path().join("aside"),
    );
    // Closed first, so that all of it is in the one file.
    pair.home = Log::open(&aside, SMALL).unwrap();
    let old = fs::read(home.join("log.db")).unwrap();
    pair.home = Log::open(&home, SMALL).unwrap();
    pair.home.put_chat(&named("a2", "one")).unwrap();
    say(&mut pair.home, "a2", "resumed");
    pair.copy(9, usize::MAX);

    pair.home = Log::open(&aside, SMALL).unwrap();
    fs::write(home.join("log.db"), old).unwrap();
    pair.home = Log::open(&home, SMALL).unwrap();
    pair.copy.begin_anew().unwrap();
    pair.copy.delete(&pair.home.gone(0, 9).unwrap()).unwrap();
    pair.copy(9, usize::MAX);
    let resumed = |pair: &Pair| {
        let earlier = Log::open(&pair.folder.path().join("copy/1"), SMALL).unwrap();
        earlier.chat("a2").is_ok()
    };
    assert!(resumed(&pair));
    pair.home.put_chat(&named("a3", "one")).unwrap();
    pair.home.delete_conversation("echo", "one").unwrap();
    pair.copy(9, usize::MAX);
    assert!(!resumed(&pair));
}

/// Deleted, resumed, and deleted again on a log put back from between: that log knows the
/// conversation as deleted and has no chat of it, and the earlier copy has the resumed one.
#[test]
fn a_second_deletion_reaches_what_a_backup_put_back_has_not() {
    let mut pair = pair();
    pair.home.delete_conversation("echo", "one").unwrap();
    let (home, aside) = (
        pair.folder.path().join("home"),
        pair.folder.path().join("aside"),
    );
    pair.home = Log::open(&aside, SMALL).unwrap();
    let old = fs::read(home.join("log.db")).unwrap();
    pair.home = Log::open(&home, SMALL).unwrap();
    pair.home.put_chat(&named("a2", "one")).unwrap();
    say(&mut pair.home, "a2", "resumed");
    pair.copy(9, usize::MAX);

    pair.home = Log::open(&aside, SMALL).unwrap();
    fs::write(home.join("log.db"), old).unwrap();
    pair.home = Log::open(&home, SMALL).unwrap();
    pair.copy.begin_anew().unwrap();
    pair.copy(9, usize::MAX);
    let resumed = |pair: &Pair| {
        let earlier = Log::open(&pair.folder.path().join("copy/1"), SMALL).unwrap();
        earlier.chat("a2").is_ok()
    };
    assert!(resumed(&pair));
    pair.home.delete_conversation("echo", "one").unwrap();
    pair.copy(9, usize::MAX);
    assert!(!resumed(&pair));
}

#[test]
fn a_home_hears_of_every_deletion_and_of_each_once() {
    let mut pair = pair();
    pair.copy(9, 1);
    let gone = |from: usize, to: usize| -> Vec<Gone> {
        let named = (from..to).map(|n| crate::delete::never_had(-1, "echo", &format!("old {n}")));
        named.collect()
    };
    pair.copy.delete(&gone(0, 2500)).unwrap();
    let hear = |pair: &mut Pair| {
        let mut heard = Vec::new();
        loop {
            let gone = pair.copy.answer().unwrap().gone;
            let Some(last) = gone.last() else {
                return heard;
            };
            pair.copy.heard(last.rev).unwrap();
            heard.extend(gone.into_iter().map(|gone| gone.conversation.unwrap()));
        }
    };
    let all: Vec<_> = (0..2500).map(|n| format!("old {n}")).collect();
    assert_eq!(hear(&mut pair), all);
    pair.reopen();
    assert_eq!(pair.unsaid(), [] as [&str; 0]);
    // The home says all of them itself, so none is left to count on from.
    let mut said = gone(0, 2500);
    for (gone, rev) in said.iter_mut().zip(100..) {
        gone.rev = rev;
    }
    pair.copy.delete(&said).unwrap();
    pair.copy.delete(&gone(2500, 2501)).unwrap();
    assert_eq!(hear(&mut pair), ["old 2500"]);
    // Another log of it is told of all again.
    pair.copy.begin_anew().unwrap();
    assert_eq!(hear(&mut pair).len(), 2501);
}

#[test]
fn a_deleted_chat_goes_ahead_of_the_rest_and_on_a_full_disk() {
    let mut pair = pair();
    say(&mut pair.home, "a", "only-in-a");
    pair.copy(9, 1);
    pair.home.put_chat(&named("b", "two")).unwrap();
    for n in 0..5 {
        say(&mut pair.home, "b", &format!("row {n}"));
    }
    pair.home.delete_chat("a").unwrap();
    let at = pair.copy.stands().unwrap().unwrap();
    let folder = pair.folder.path().join("copy");
    let full = Room {
        accept: u64::MAX,
        delete: 0,
    };
    // Dropped first, so that it is not open twice.
    pair.copy = Copied::open(&pair.folder.path().join("aside"), SMALL).unwrap();
    pair.copy = Copied::open(&folder, full).unwrap();
    let step = pair.home.changes(Some(&at), 2, usize::MAX).unwrap();
    assert!(matches!(pair.copy.take(&step), Err(Error::DiskFull)));
    let gone = pair.home.gone(at.rev, 9).unwrap();
    pair.copy.delete(&gone).unwrap();
    pair.copy.delete(&gone).unwrap();
    pair.deleted("only-in-a");
    assert_eq!(pair.copy.stands().unwrap(), Some(at));

    pair.reopen();
    pair.copy(2, usize::MAX);
    pair.same();
}

#[test]
fn files_follow_in_parts() {
    let mut pair = pair();
    let bytes = b"0123456789".repeat(3);
    let mut with = entry("picture", Kind::Reply);
    with.content.files = vec![picture(&bytes), picture(b"lost")];
    pair.home.append("a", &[with], None).unwrap();
    pair.copy(9, 1);
    let wants = pair.copy.answer().unwrap().wants;
    assert_eq!(wants.len(), 2);
    let row = pair.home.page("a", None, 1).unwrap().rows.pop().unwrap();
    let (hash, lost) = (&row.files[0].hash, &row.files[1].hash);
    pair.copy.add_file(lost, 0, None).unwrap();

    let part = |pair: &Pair, from| pair.home.file_part(hash, from, 16).unwrap().unwrap();
    pair.copy.add_file(hash, 0, Some(&part(&pair, 0))).unwrap();
    // The same part again; and a delete between keeps what came.
    pair.copy.add_file(hash, 0, Some(&part(&pair, 0))).unwrap();
    pair.home.put_chat(&named("b", "two")).unwrap();
    pair.home.delete_chat("b").unwrap();
    pair.copy(9, 1);
    pair.reopen();
    let wants = pair.copy.answer().unwrap().wants;
    let have = wants.iter().find(|want| want.hash == *hash).unwrap().have;
    assert_eq!(have, 16);
    assert_eq!(pair.copy.log().file(hash).unwrap(), None);
    // Other bytes than its name says: from the beginning.
    pair.copy.add_file(hash, 16, Some(&[0; 14])).unwrap();
    assert_eq!(
        pair.copy.answer().unwrap().wants[..]
            .iter()
            .map(|want| want.have)
            .max(),
        Some(0)
    );
    for from in [0, 16] {
        pair.copy
            .add_file(hash, from, Some(&part(&pair, from)))
            .unwrap();
    }
    assert_eq!(pair.copy.log().file(hash).unwrap().unwrap(), bytes);
    // A name that is none, from a home that is not to be trusted with paths.
    let mut step = pair.home.changes(None, 9, usize::MAX).unwrap();
    step.from = pair.copy.stands().unwrap();
    for change in &mut step.changes {
        if let Change::Row(row) = change {
            row.files[0].hash = "../../out".into();
        }
    }
    assert!(pair.copy.take(&step).is_err());
}

#[test]
fn sums_tell_a_copy_that_lacks_a_row_or_has_an_older_one() {
    let mut pair = pair();
    pair.home.put_chat(&named("b", "two")).unwrap();
    for (n, chat) in ["a", "b", "a"].into_iter().enumerate() {
        say(&mut pair.home, chat, &format!("MARKED {n}"));
    }
    let chats = ["a", "b", "never"].map(String::from);
    pair.copy(100, 9);
    let sums = pair.copy.sums(&chats).unwrap();
    assert_eq!(sums.at, Some(pair.home.position().unwrap()));
    assert_eq!(sums.chats["a"], pair.home.sum("a").unwrap());
    assert_eq!(sums.chats["b"], pair.home.sum("b").unwrap());
    assert_eq!(
        (sums.chats["a"].rows, &sums.chats["never"]),
        (2, &Sum::default())
    );
    assert!(!format!("{sums:?}").contains("MARKED"));

    // Only what changed after it is asked about, and all of another log.
    assert_eq!(pair.home.changed_after(sums.at.as_ref()).unwrap(), [""; 0]);
    assert_eq!(pair.home.changed_after(None).unwrap(), ["a", "b"]);
    say(&mut pair.home, "b", "more");
    assert_eq!(pair.home.changed_after(sums.at.as_ref()).unwrap(), ["b"]);
    let elsewhere = Position {
        epoch: "another".into(),
        ..sums.at.clone().unwrap()
    };
    assert_eq!(
        pair.home.changed_after(Some(&elsewhere)).unwrap(),
        ["a", "b"]
    );
    pair.copy(100, 9);

    // What went wrong in the copy alone.
    let db = &pair.copy.log().db;
    db.execute("DELETE FROM row WHERE chat = 1 AND key = 2", [])
        .unwrap();
    db.execute("UPDATE row SET rev = -1 WHERE chat = 2 AND key = 1", [])
        .unwrap();
    let sums = pair.copy.sums(&chats).unwrap();
    let home = |chat: &str| pair.home.sum(chat).unwrap();
    assert_eq!((sums.chats["a"].rows, home("a").rows), (1, 2));
    assert_eq!(sums.chats["b"].rows, home("b").rows);
    assert_ne!(sums.chats["b"].hash, home("b").hash);

    // A chat deleted there is not one that lacks rows.
    pair.home.delete_conversation("echo", "one").unwrap();
    pair.copy.delete(&pair.home.gone(0, 9).unwrap()).unwrap();
    assert!(!pair.copy.sums(&chats).unwrap().chats.contains_key("a"));
}
