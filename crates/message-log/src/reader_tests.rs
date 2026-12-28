//! Reading as an app does: from the computer's log, from its copy, and from one to the other.

use crate::{copy_tests::*, tests::*, *};

const ALL: usize = usize::MAX;

/// An app's own: the rows of the chats it has open, by key, and where it stands.
struct App {
    open: Vec<String>,
    rows: Vec<Row>,
    at: Position,
}

impl App {
    fn reading(log: &Log, open: &[&str]) -> Self {
        let mut rows = Vec::new();
        for chat in open {
            let page = log.read_page(chat, None, ALL, ALL).unwrap();
            rows.extend(page.rows.into_iter().chain(page.waiting));
        }
        let open = open.iter().map(|chat| (*chat).to_owned()).collect();
        let at = log.position().unwrap();
        Self { open, rows, at }
    }

    /// Takes all that is new, `limit` rows at a time; false when it is to wait.
    fn follow(&mut self, limit: usize, news: impl Fn(&Position, &[String], usize) -> News) -> bool {
        loop {
            let News::After(after) = news(&self.at, &self.open, limit) else {
                return false;
            };
            for row in after.rows {
                self.rows
                    .retain(|had| (&had.chat, had.key) != (&row.chat, row.key));
                self.rows.push(row);
            }
            self.at = after.at;
            if !after.more {
                self.rows.sort_by_key(|row| (row.chat.clone(), row.key));
                return true;
            }
        }
    }

    fn follow_home(&mut self, log: &Log) -> bool {
        self.follow(2, |at, open, limit| log.news(at, open, limit, ALL).unwrap())
    }

    fn follow_copy(&mut self, copy: &Copied) -> bool {
        self.follow(2, |at, open, limit| {
            copy.news(at, open, limit, ALL).unwrap()
        })
    }

    fn has(&self, log: &Log) {
        let mut all = Vec::new();
        for chat in &self.open {
            let page = log.read_page(chat, None, ALL, ALL).unwrap();
            all.extend(page.rows.into_iter().chain(page.waiting));
        }
        all.sort_by_key(|row| (row.chat.clone(), row.key));
        assert_eq!(self.rows, all);
    }
}

#[test]
fn an_app_goes_from_a_computer_to_its_copy_and_back() {
    let mut pair = pair();
    for what in ["one", "two", "three"] {
        say(&mut pair.home, "a", what);
    }
    pair.copy(ALL, 9);
    let mut app = App::reading(&pair.home, &["a"]);
    assert!(app.follow_copy(&pair.copy));

    // The computer said more, and to the app too, before the copy has it.
    pair.home.accept("a", &message("sent")).unwrap();
    say(&mut pair.home, "a", "four");
    assert!(app.follow_home(&pair.home));
    app.has(&pair.home);
    assert!(!app.follow_copy(&pair.copy), "it is behind");
    assert!(matches!(
        pair.copy.news(&app.at, &[], 9, ALL).unwrap(),
        News::Behind
    ));

    // Nor once the computer started again, whose new opening the copy has not heard of.
    pair.reopen_home();
    say(&mut pair.home, "a", "five");
    assert!(app.follow_home(&pair.home));
    assert!(matches!(
        pair.copy.news(&app.at, &[], 9, ALL).unwrap(),
        News::Behind
    ));
    pair.copy(1, 1);
    assert!(!app.follow_copy(&pair.copy), "still on its way");

    pair.copy(ALL, 9);
    say(&mut pair.home, "a", "six");
    pair.copy(ALL, 9);
    assert!(app.follow_copy(&pair.copy));
    app.has(&pair.home);
    say(&mut pair.home, "a", "seven");
    assert!(app.follow_home(&pair.home), "and back");
    app.has(&pair.home);
}

#[test]
fn a_position_of_another_log_is_read_anew() {
    let mut pair = pair();
    say(&mut pair.home, "a", "one");
    pair.copy(ALL, 9);
    let app = App::reading(&pair.home, &["a"]);
    let other = tempfile::tempdir().unwrap();
    pair.home = Log::open(other.path(), SMALL).unwrap();
    pair.home.put_chat(&named("b", "one")).unwrap();
    assert!(matches!(
        pair.home.news(&app.at, &[], 9, ALL).unwrap(),
        News::Anew
    ));
    pair.copy.begin_anew().unwrap();
    pair.copy(ALL, 9);
    assert!(matches!(
        pair.copy.news(&app.at, &[], 9, ALL).unwrap(),
        News::Anew
    ));
}

#[test]
fn the_news_name_other_chats_and_deleted_ones_in_short() {
    let mut pair = pair();
    pair.home.put_chat(&named("b", "two")).unwrap();
    pair.home.put_chat(&named("c", "three")).unwrap();
    pair.copy(ALL, 9);
    let at = pair.home.position().unwrap();
    say(&mut pair.home, "a", "one");
    say(&mut pair.home, "b", "two");
    pair.home.delete_chat("c").unwrap();
    let home = pair.home.news(&at, &["a".into()], 9, ALL).unwrap();
    pair.copy(ALL, 9);
    let copy = pair.copy.news(&at, &["a".into()], 9, ALL).unwrap();
    for news in [home, copy] {
        let News::After(news) = news else { panic!() };
        let rows: Vec<_> = news.rows.iter().map(|row| row.chat.as_str()).collect();
        assert_eq!(rows, ["a"]);
        let chats: Vec<_> = (news.chats.iter())
            .map(|kept| (kept.chat.id.as_str(), kept.n))
            .collect();
        assert_eq!(chats, [("a", 1), ("b", 1)]);
        let gone: Vec<_> = news.gone.iter().map(|gone| &*gone.chat).collect();
        assert_eq!(gone, ["c"]);
    }
    // What is deleted at the copy is told before its home says so.
    let at = pair.copy.position().unwrap().unwrap();
    pair.copy.delete_conversation("echo", "two").unwrap();
    let News::After(news) = pair.copy.news(&at, &[], 9, ALL).unwrap() else {
        panic!()
    };
    assert!(
        news.gone.iter().any(|gone| gone.chat == "b"),
        "{:?}",
        news.gone
    );
}

#[test]
fn a_page_ends_at_its_bytes_and_goes_on_before_its_first() {
    let mut pair = pair();
    for no in 0..30 {
        say(&mut pair.home, "a", &format!("{no:0100}"));
    }
    let newest = pair.home.read_page("a", None, 50, 1000).unwrap();
    assert_eq!((newest.rows.len(), newest.more), (10, true));
    let older = pair.home.read_page("a", newest.rows[0].n, 50, 1).unwrap();
    assert_eq!((older.rows[0].n, older.rows.len()), (Some(20), 1));
    assert_eq!(newest.at, pair.home.position().unwrap());
}

/// What only an earlier copy has is listed, read and deleted like the rest.
#[test]
fn a_chat_its_computer_lost_is_still_kept() {
    let mut pair = pair();
    say(&mut pair.home, "a", "lost-heron-words");
    pair.home.put_chat(&named("b", "both")).unwrap();
    pair.copy(ALL, 9);
    let other = tempfile::tempdir().unwrap();
    pair.home = Log::open(other.path(), SMALL).unwrap();
    pair.home.put_chat(&named("b2", "both")).unwrap();
    pair.copy.begin_anew().unwrap();
    pair.copy(ALL, 9);
    let ids = |copy: &Copied| {
        let kept = copy.kept().unwrap().into_iter();
        let mut ids: Vec<_> = kept.map(|kept| kept.chat.id).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(&pair.copy), ["a", "b2"]);
    let page = pair.copy.read_page("a", None, 9, ALL).unwrap();
    assert_eq!(page.rows[0].text, "lost-heron-words");
    pair.copy.delete_conversation("echo", "one").unwrap();
    assert_eq!(ids(&pair.copy), ["b2"]);
    assert!(matches!(
        pair.copy.read_page("a", None, 9, ALL),
        Err(Error::NoChat | Error::Gone)
    ));
    pair.copy_deleted("lost-heron-words");
}
