//! [`LogBook`] against a stand-in for a server and its logs.

use super::*;
use serde_json::{Value, json};
use vendetta_app_wire::LogEpoch;

const HERE: &str = "here";
const CHAT: &str = "chat";

/// One computer's log, answering as the app's server does.
#[derive(Clone, Default)]
struct Log {
    epoch: String,
    rev: u64,
    rows: Vec<LogRow>,
    chats: BTreeMap<String, (u64, i64)>,
    gone: Vec<(u64, String)>,
    before: Vec<LogEpoch>,
    /// Rows and chats one answer brings.
    most: usize,
}

impl Log {
    fn new(rows: u64) -> Self {
        let mut log = Self {
            epoch: "first".into(),
            most: 1000,
            ..Self::default()
        };
        for _ in 0..rows {
            log.say(CHAT);
        }
        log
    }

    fn next(&mut self) -> u64 {
        self.rev += 1;
        self.rev
    }

    fn say(&mut self, chat: &str) {
        let rev = self.next();
        let key = self.rows.iter().filter(|row| row.chat == chat).count() as u64 + 1;
        self.rows.push(LogRow {
            chat: chat.into(),
            key,
            n: Some(key),
            rev,
            kind: "reply".into(),
            ts: rev as i64,
            ..LogRow::default()
        });
        self.chats.insert(chat.into(), (rev, rev as i64));
    }

    /// Moves row `key` of the chat to the place `to`, as a reading again does.
    fn put(&mut self, key: u64, to: u64) {
        let of = |row: &&mut LogRow| row.chat == CHAT;
        let mut rows: Vec<_> = self.rows.iter_mut().filter(of).collect();
        rows.sort_by_key(|row| (row.n, row.key));
        let from = rows.iter().position(|row| row.key == key).unwrap();
        let row = rows.remove(from);
        rows.insert(to as usize - 1, row);
        for (n, row) in (1..).zip(rows) {
            if row.n != Some(n) {
                self.rev += 1;
                (row.n, row.rev) = (Some(n), self.rev);
            }
        }
    }

    fn remove(&mut self, chat: &str) {
        let rev = self.next();
        self.rows.retain(|row| row.chat != chat);
        self.chats.remove(chat);
        self.gone.push((rev, chat.into()));
    }

    fn place(&self, rev: u64) -> LogPlace {
        LogPlace {
            epoch: self.epoch.clone(),
            rev,
            seen: self.rev,
            before: self.before.clone(),
        }
    }

    fn chat(&self, id: &str) -> LogChat {
        let rows = self.rows.iter().filter(|row| row.chat == id);
        LogChat {
            id: id.into(),
            n: rows.filter_map(|row| row.n).max().unwrap_or(0),
            ts: self.chats[id].1,
            ..LogChat::default()
        }
    }

    fn answer(&mut self, ask: &Ask) -> Value {
        let args = &ask.args;
        let chat = args.chat.as_deref().unwrap_or_default();
        match ask.action {
            "chats" => {
                let mut chats: Vec<_> = self.chats.keys().map(|id| self.chat(id)).collect();
                chats.sort_by_key(|chat| std::cmp::Reverse((chat.ts, chat.id.clone())));
                if let Some(after) = &args.after {
                    chats.retain(|chat| (chat.ts, chat.id.clone()) < *after);
                }
                let more = chats.len() > self.most;
                chats.truncate(self.most);
                json!(LogChats { chats, more })
            }
            "page" => {
                let before = args.before.unwrap_or(u64::MAX);
                let mut rows: Vec<_> = self.rows.iter().filter(|row| row.chat == chat).collect();
                rows.retain(|row| row.n.is_none_or(|n| n < before));
                rows.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
                let limit = args.limit.unwrap() as usize;
                let more = rows.len() > limit;
                let rows = rows.split_off(rows.len().saturating_sub(limit));
                json!(LogPage {
                    rows: rows.into_iter().cloned().collect(),
                    more,
                    at: self.place(self.rev),
                })
            }
            "changes" => {
                let after = args.at.as_ref().unwrap();
                if after.epoch != self.epoch {
                    return json!({"anew": true});
                }
                if after.rev > self.rev {
                    return json!({"behind": true});
                }
                let mut rows: Vec<_> = self.rows.iter().filter(|row| row.rev > after.rev).collect();
                rows.sort_by_key(|row| row.rev);
                let more = rows.len() > self.most;
                rows.truncate(self.most);
                let to = if more {
                    rows[self.most - 1].rev
                } else {
                    self.rev
                };
                let within = |rev: u64| rev > after.rev && rev <= to;
                let told: BTreeSet<_> = rows.iter().map(|row| row.chat.clone()).collect();
                json!(LogChanges {
                    chats: told.iter().map(|id| self.chat(id)).collect(),
                    gone: (self.gone.iter())
                        .filter(|(rev, _)| within(*rev))
                        .map(|(_, id)| id.clone())
                        .collect(),
                    rows: (rows.into_iter())
                        .filter(|row| args.open.contains(&row.chat))
                        .cloned()
                        .collect(),
                    at: Some(self.place(to)),
                    more,
                    ..LogChanges::default()
                })
            }
            "delete" => {
                self.remove(chat);
                json!({"deleted": true})
            }
            other => panic!("{other}"),
        }
    }
}

/// A book, and the actions it asked for.
#[derive(Default)]
struct App {
    book: LogBook,
    asked: Vec<&'static str>,
}

impl App {
    fn answer(&mut self, log: &mut Log, ask: &Ask) -> Changed {
        self.asked.push(ask.action);
        let value = match ask.action {
            "computers" => json!({"computers":
                [{"worker": HERE, "name": "Here", "at": log.place(log.rev)}]}),
            _ => log.answer(ask),
        };
        self.book.answered(&ask.id, &value.to_string())
    }

    /// Asks and answers until there is nothing left to ask.
    fn settle(&mut self, log: &mut Log) -> Vec<&'static str> {
        self.asked.clear();
        for _ in 0..100 {
            let asks = self.book.asks();
            if asks.is_empty() {
                return self.asked.clone();
            }
            for ask in asks {
                self.answer(log, &ask);
            }
        }
        panic!("it asks on and on: {:?}", self.asked);
    }

    /// The chat open, and everything read.
    fn open(log: &mut Log) -> Self {
        let mut app = Self::default();
        app.book.connected();
        app.book.open(HERE, CHAT);
        app.settle(log);
        app
    }

    fn told(&mut self, log: &mut Log) -> Vec<&'static str> {
        self.book.told(Some(HERE));
        self.settle(log)
    }

    /// The chat's rows are the log's newest, by name and place, `count` of them.
    fn shows(&self, log: &Log, count: usize) {
        let of = |row: &&LogRow| row.chat == CHAT;
        let mut newest: Vec<_> = log.rows.iter().filter(of).collect();
        newest.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
        let newest = newest.split_off(newest.len() - count);
        assert_eq!(self.book.rows(HERE, CHAT), newest);
        let stand = self.book.stand(HERE, CHAT);
        assert!(stand.read && !stand.catching_up, "{stand:?}");
    }

    fn kept(&self) -> Vec<String> {
        let kept = self.book.kept().into_iter();
        kept.map(|kept| kept.chat.id).collect()
    }
}

#[test]
fn a_chat_shows_its_newest_page_at_once_then_older_ones() {
    let mut log = Log::new(120);
    let mut app = App::default();
    app.book.open(HERE, CHAT);
    // Before anything else is known.
    let first = app.book.asks();
    let page = first.iter().find(|ask| ask.action == "page").unwrap();
    app.answer(&mut log, page);
    app.shows(&log, 50);
    assert!(app.book.stand(HERE, CHAT).more);
    for (count, more) in [(100, true), (120, false)] {
        app.book.older(HERE, CHAT);
        app.settle(&mut log);
        app.shows(&log, count);
        assert_eq!(app.book.stand(HERE, CHAT).more, more);
    }
    app.book.older(HERE, CHAT);
    assert!(!app.settle(&mut log).contains(&"page"));
}

#[test]
fn what_is_new_comes_once_and_an_answer_twice_or_late_changes_nothing() {
    let mut log = Log::new(3);
    let mut app = App::open(&mut log);
    log.say(CHAT);
    assert_eq!(app.told(&mut log), ["changes"]);
    app.shows(&log, 4);
    assert!(app.settle(&mut log).is_empty());

    // What is told while an answer is under way is asked for after it.
    log.say(CHAT);
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    let old = log.answer(&ask).to_string();
    log.say(CHAT);
    app.book.told(Some(HERE));
    assert!(app.book.asks().is_empty());
    app.book.answered(&ask.id, &old);
    app.settle(&mut log);
    app.shows(&log, 6);
    assert_eq!(app.book.answered(&ask.id, &old), Changed::default());
    app.shows(&log, 6);

    // An answer in parts.
    log.most = 2;
    for _ in 0..5 {
        log.say(CHAT);
    }
    assert_eq!(app.told(&mut log), ["changes"; 3]);
    app.shows(&log, 11);
}

#[test]
fn far_behind_a_chat_starts_again_from_its_newest_page() {
    let mut log = Log::new(3);
    log.say("other");
    let mut app = App::open(&mut log);
    log.most = 200;
    // Not that far: the changes bring it up, a part at a time.
    for _ in 0..500 {
        log.say(CHAT);
    }
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    app.answer(&mut log, &ask);
    assert!(app.book.stand(HERE, CHAT).catching_up);
    assert_eq!(app.settle(&mut log), ["changes"; 2]);
    assert!(!app.book.stand(HERE, CHAT).catching_up);
    app.shows(&log, 503);

    for _ in 0..15_000 {
        log.say(CHAT);
    }
    log.remove("other");
    app.book.connected();
    for ask in app.book.asks() {
        app.answer(&mut log, &ask);
    }
    // What is there stays until the page is.
    let stand = app.book.stand(HERE, CHAT);
    assert!(stand.catching_up && stand.read, "{stand:?}");
    assert_eq!(app.book.rows(HERE, CHAT).len(), 503);
    log.say(CHAT);
    app.settle(&mut log);
    assert!(app.asked.len() <= 4, "{:?}", app.asked);
    app.shows(&log, app.book.rows(HERE, CHAT).len());
    assert!(app.book.rows(HERE, CHAT).len() <= 51);
    let stand = app.book.stand(HERE, CHAT);
    assert!(stand.more && !stand.catching_up, "{stand:?}");
    let kept = app.book.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].chat.n, 15_504);
}

#[test]
fn a_chat_opened_late_or_closed_meanwhile_is_read_again() {
    let mut log = Log::new(3);
    let mut app = App::open(&mut log);
    app.book.close(HERE, CHAT);
    log.say(CHAT);
    app.told(&mut log);
    app.book.open(HERE, CHAT);
    assert!(app.book.stand(HERE, CHAT).catching_up);
    assert_eq!(app.settle(&mut log), ["page"]);
    app.shows(&log, 4);
    // Closed with nothing new, it is as it was.
    app.book.close(HERE, CHAT);
    app.book.open(HERE, CHAT);
    assert!(app.settle(&mut log).is_empty());

    // A page asked for before a change, answered after it.
    let mut late = App::default();
    late.book.open(HERE, CHAT);
    let asks = late.book.asks();
    let page = asks.iter().find(|ask| ask.action == "page").unwrap();
    let old = log.answer(page).to_string();
    log.say(CHAT);
    late.answer(&mut log, &asks[0]);
    late.book.answered(&page.id, &old);
    late.settle(&mut log);
    late.shows(&log, 5);
}

#[test]
fn rows_that_get_another_place_leave_no_hole_and_none_twice() {
    for most in [1000, 7] {
        let mut log = Log::new(120);
        let mut app = App::open(&mut log);
        log.most = most;
        // One from the end to before the page, one from before it to within, one within.
        for (key, to) in [(120, 10), (5, 100), (90, 80)] {
            log.put(key, to);
            app.told(&mut log);
            let shown = app.book.rows(HERE, CHAT).len();
            app.shows(&log, shown);
        }
        app.book.older(HERE, CHAT);
        app.settle(&mut log);
        let shown = app.book.rows(HERE, CHAT).len();
        assert!(shown >= 99, "{shown}");
        app.shows(&log, shown);
    }
}

#[test]
fn a_message_that_waits_comes_last_until_it_has_its_place() {
    let mut log = Log::new(2);
    log.say(CHAT);
    log.rows[2].n = None;
    log.rows[2].state = Some("waiting".into());
    let mut app = App::open(&mut log);
    log.say(CHAT);
    log.rows[3].n = Some(3);
    app.told(&mut log);
    let keys = |app: &App| -> Vec<_> {
        let rows = app.book.rows(HERE, CHAT);
        rows.iter().map(|row| row.key).collect()
    };
    assert_eq!(keys(&app), [1, 2, 4, 3]);
    let rev = log.next();
    (log.rows[2].n, log.rows[2].rev) = (Some(4), rev);
    app.told(&mut log);
    app.shows(&log, 4);
}

#[test]
fn a_log_not_as_far_keeps_what_is_here_and_another_log_is_read_anew() {
    let mut log = Log::new(3);
    let copy = log.clone();
    log.say(CHAT);
    let mut app = App::open(&mut log);
    // The same computer's copy, which has yet to come this far.
    let mut copy = Log { rev: 3, ..copy };
    app.book.connected();
    app.settle(&mut copy);
    let stand = app.book.stand(HERE, CHAT);
    assert!(stand.catching_up && stand.read, "{stand:?}");
    assert_eq!(app.book.rows(HERE, CHAT).len(), 4);
    app.told(&mut log);
    app.shows(&log, 4);

    // Another log there: what is shown stays until that is read.
    let mut other = Log::new(1);
    other.epoch = "other".into();
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    app.answer(&mut other, &ask);
    assert_eq!(app.book.rows(HERE, CHAT).len(), 4);
    app.settle(&mut other);
    app.shows(&other, 1);
}

#[test]
fn every_chat_kept_is_listed_and_a_deleted_one_goes() {
    let mut log = Log::new(1);
    for chat in ["before-clear", "old", "older"] {
        log.say(chat);
    }
    log.most = 2;
    let mut app = App::open(&mut log);
    assert_eq!(app.kept(), ["older", "old", "before-clear", CHAT]);
    log.say("old");
    app.told(&mut log);
    assert_eq!(app.kept(), ["old", "older", "before-clear", CHAT]);

    app.book.delete(HERE, "before-clear");
    let ask = app.book.asks().remove(0);
    assert_eq!(ask.action, "delete");
    assert_eq!(app.kept().len(), 4, "until it is gone");
    app.answer(&mut log, &ask);
    assert_eq!(app.kept(), ["old", "older", CHAT]);
    // Refused, it stays.
    app.book.delete(HERE, "old");
    let ask = app.book.asks().remove(0);
    app.book.answered(&ask.id, r#"{"deleted": false}"#);
    assert_eq!(app.kept(), ["old", "older", CHAT]);
    app.book.delete(HERE, "old");
    let ask = app.book.asks().remove(0);
    app.book.failed(&ask.id);
    app.settle(&mut log);
    assert_eq!(app.kept(), ["old", "older", CHAT]);

    // Elsewhere, also while the app was away.
    log.remove(CHAT);
    app.book.connected();
    app.settle(&mut log);
    assert_eq!(app.kept(), ["old", "older"]);
    assert!(app.book.stand(HERE, CHAT).gone);
}

#[test]
fn a_book_saved_shows_the_same_and_goes_on_from_there() {
    let mut log = Log::new(150);
    let mut app = App::open(&mut log);
    app.book.older(HERE, CHAT);
    app.settle(&mut log);
    app.book.older(HERE, CHAT);
    app.settle(&mut log);
    app.shows(&log, 150);
    let mut again = App {
        book: LogBook::restored(&app.book.saved()),
        ..App::default()
    };
    // With no connection yet.
    assert_eq!(again.kept(), [CHAT]);
    again.shows(&log, SAVED);
    assert!(again.book.stand(HERE, CHAT).more);
    log.say(CHAT);
    again.book.open(HERE, CHAT);
    again.book.connected();
    assert_eq!(again.settle(&mut log), ["computers", "changes"]);
    again.shows(&log, SAVED + 1);
    assert!(LogBook::restored("{").kept().is_empty());
}

#[test]
fn a_refused_ask_waits_for_a_reason_to_go_again() {
    let mut log = Log::new(1);
    let mut app = App::default();
    app.book.open(HERE, CHAT);
    for ask in app.book.asks() {
        app.book.failed(&ask.id);
    }
    assert!(app.book.stand(HERE, CHAT).failed);
    assert!(app.book.asks().is_empty());
    // An answer that says nothing it knows is one too.
    app.book.open(HERE, CHAT);
    let ask = app.book.asks().remove(0);
    app.book.answered(&ask.id, "[]");
    assert!(app.book.stand(HERE, CHAT).failed);
    app.book.connected();
    app.settle(&mut log);
    app.shows(&log, 1);
}
