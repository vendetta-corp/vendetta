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
    /// Every epoch before this one; a place names the last 16.
    before: Vec<LogEpoch>,
    /// The coordinator's copy, which may be behind.
    copy: bool,
    /// How many changes its computer has that this copy has yet to take.
    ahead: u64,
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

    fn stands(&self) -> (String, u64) {
        (self.epoch.clone(), self.rev)
    }

    fn place(&self, rev: u64) -> LogPlace {
        LogPlace {
            epoch: self.epoch.clone(),
            rev,
            seen: self.rev + self.ahead,
            before: self.before[self.before.len().saturating_sub(16)..].to_vec(),
        }
    }

    /// It is opened again, as by a worker that starts.
    fn reopen(&mut self) {
        self.before.push(LogEpoch {
            epoch: std::mem::replace(&mut self.epoch, format!("epoch {}", self.before.len())),
            until: self.rev,
        });
    }

    fn copied(&self) -> Self {
        Self {
            copy: true,
            ..self.clone()
        }
    }

    /// Why it answers nothing after `after`, if so.
    fn refuses(&self, after: &LogPlace) -> Option<&'static str> {
        let until = |before: &[LogEpoch], epoch: &str| {
            let mut before = before.iter();
            before.find(|one| one.epoch == epoch).map(|one| one.until)
        };
        let reached = after.rev.max(after.seen);
        if after.epoch == self.epoch {
            return (reached > self.rev).then_some(if self.copy { "behind" } else { "anew" });
        }
        let named = if self.copy {
            self.place(self.rev).before
        } else {
            self.before.clone()
        };
        match until(&named, &after.epoch) {
            Some(until) => (reached > until).then_some("anew"),
            None if self.copy
                && until(&after.before, &self.epoch).is_some_and(|until| self.rev <= until) =>
            {
                Some("behind")
            }
            None => Some("anew"),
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
            "computers" => json!({"computers":
                [{"worker": HERE, "name": "Here", "at": self.place(self.rev)}]}),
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
                if let Some(why) = self.refuses(after) {
                    return json!({why: true});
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
        self.book.answered(&ask.id, &log.answer(ask).to_string())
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
        let brief = |rows: Vec<&LogRow>| -> Vec<_> {
            rows.iter().map(|row| (row.key, row.n, row.rev)).collect()
        };
        assert_eq!(brief(self.book.rows(HERE, CHAT)), brief(newest));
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
    assert_eq!(app.asked, ["computers", "page", "chats"]);
    app.shows(&log, app.book.rows(HERE, CHAT).len());
    assert!(app.book.rows(HERE, CHAT).len() <= 51);
    let stand = app.book.stand(HERE, CHAT);
    assert!(stand.more && !stand.catching_up, "{stand:?}");
    let kept = app.book.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].chat.n, 15_504);
}

#[test]
fn a_copy_on_its_way_is_followed_without_passing_over_what_it_has_yet_to_take() {
    let mut log = Log::new(3);
    let mut app = App::open(&mut log);
    (log.most, log.ahead) = (200, 20_000);
    for part in 1..=5 {
        for _ in 0..450 {
            log.say(CHAT);
        }
        log.say(&format!("chat {part}"));
        log.ahead -= 451;
        app.told(&mut log);
        let shown = app.book.rows(HERE, CHAT).len();
        app.shows(&log, shown);
        assert_eq!(app.book.kept().len(), 1 + part);
    }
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
fn a_closed_chat_keeps_its_newest_rows_and_opens_from_them_without_a_hole() {
    let mut log = Log::new(400);
    let mut app = App::open(&mut log);
    for _ in 0..3 {
        app.book.older(HERE, CHAT);
        app.settle(&mut log);
    }
    app.shows(&log, 200);
    app.book.older(HERE, CHAT);
    let late = app.book.asks().remove(0);
    app.book.close(HERE, CHAT);
    app.answer(&mut log, &late);
    app.shows(&log, KEPT);
    app.book.open(HERE, CHAT);
    assert!(app.settle(&mut log).is_empty());
    app.book.older(HERE, CHAT);
    app.settle(&mut log);
    app.shows(&log, KEPT + 50);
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
    let mut copy = copy.copied();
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
    let gone = app.answer(&mut log, &ask).gone;
    assert_eq!(gone, BTreeSet::from([(HERE.into(), "before-clear".into())]));
    assert_eq!(app.kept(), ["old", "older", CHAT]);
    // Refused, it stays.
    app.book.delete(HERE, "old");
    let ask = app.book.asks().remove(0);
    app.book.answered(&ask.id, r#"{"deleted": false}"#);
    assert_eq!(app.kept(), ["old", "older", CHAT]);
    app.book.delete(HERE, "old");
    let ask = app.book.asks().remove(0);
    app.book.failed(&ask.id, Some("No"));
    app.settle(&mut log);
    assert_eq!(app.kept(), ["old", "older", CHAT]);

    // Elsewhere, also while the app was away.
    log.remove(CHAT);
    app.book.connected();
    let mut gone = BTreeSet::new();
    for ask in app.book.asks() {
        gone.append(&mut app.answer(&mut log, &ask).gone);
    }
    assert!(gone.contains(&(HERE.into(), CHAT.into())));
    app.settle(&mut log);
    assert_eq!(app.kept(), ["old", "older"]);
    assert!(app.book.stand(HERE, CHAT).gone);
}

#[test]
fn a_chat_deleted_where_no_change_told_of_it_leaves_no_rows_here() {
    let mut log = Log::new(1);
    ["open", "closed"].into_iter().for_each(|id| log.say(id));
    let mut app = App::open(&mut log);
    for id in ["closed", "open", "not logged yet"] {
        app.book.open(HERE, id);
        app.settle(&mut log);
    }
    app.book.close(HERE, "closed");
    log.say("listed");
    app.told(&mut log);
    let deleted = ["open", "closed", "listed"];
    deleted.into_iter().for_each(|id| log.remove(id));
    log.say(CHAT);
    app.book.told(Some(HERE));
    let changes = app.book.asks().remove(0);
    app.book.answered(&changes.id, r#"{"anew": true}"#);
    let (mut changed, mut gone) = (BTreeSet::new(), BTreeSet::new());
    loop {
        // The rows last: a list alone must do.
        let mut asks = app.book.asks();
        asks.sort_by_key(|ask| ask.action == "page");
        if asks.is_empty() {
            break;
        }
        for ask in asks {
            let mut answer = app.answer(&mut log, &ask);
            changed.append(&mut answer.chats);
            gone.append(&mut answer.gone);
        }
    }
    // Also of one whose rows were never here: a picture may be.
    let deleted = deleted.map(|id| (HERE.into(), id.into()));
    assert_eq!(gone, BTreeSet::from(deleted));
    for id in ["open", "closed"] {
        assert!(changed.contains(&(HERE.into(), id.into())), "{id}");
        assert!(app.book.rows(HERE, id).is_empty(), "{id}");
        assert!(app.book.stand(HERE, id).gone, "{id}");
    }
    assert!(!app.book.saved().contains("closed"));
    log.say("not logged yet");
    app.told(&mut log);
    assert_eq!(app.book.rows(HERE, "not logged yet").len(), 1);
    app.shows(&log, 2);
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
    again.shows(&log, KEPT);
    assert!(again.book.stand(HERE, CHAT).more);
    log.say(CHAT);
    again.book.open(HERE, CHAT);
    again.book.connected();
    assert_eq!(again.settle(&mut log), ["computers", "changes"]);
    again.shows(&log, KEPT + 1);
    assert!(LogBook::restored("{").kept().is_empty());
}

#[test]
fn a_listing_cut_short_starts_again() {
    let mut log = Log::new(1);
    for chat in ["old", "older"] {
        log.say(chat);
    }
    log.most = 1;
    let mut app = App::default();
    for _ in 0..2 {
        for ask in app.book.asks() {
            app.answer(&mut log, &ask);
        }
    }
    assert_eq!(app.kept(), ["older"]);
    let restored = LogBook::restored(&app.book.saved());
    app.book.connected();
    for book in [app.book, restored] {
        let mut app = App {
            book,
            ..App::default()
        };
        app.settle(&mut log);
        assert_eq!(app.kept(), ["older", "old", CHAT]);
    }
}

#[test]
fn an_answer_to_an_earlier_listing_does_not_end_the_next() {
    let mut log = Log::new(1);
    log.say("old");
    log.most = 1;
    let mut app = App::default();
    for _ in 0..2 {
        for ask in app.book.asks() {
            app.answer(&mut log, &ask);
        }
    }
    app.book.told(Some(HERE));
    let asks = app.book.asks();
    let of = |action| asks.iter().find(|ask| ask.action == action).unwrap();
    let last = log.answer(of("chats")).to_string();
    app.book.answered(&of("changes").id, r#"{"anew": true}"#);
    let computers = app.book.asks().remove(0);
    app.answer(&mut log, &computers);
    app.book.answered(&of("chats").id, &last);
    app.settle(&mut log);
    assert_eq!(app.kept(), ["old", CHAT]);
}

#[test]
fn a_place_too_many_epochs_on_is_not_read_on_and_on() {
    let mut log = Log::new(1);
    log.say("old");
    let mut app = App::open(&mut log);
    (0..20).for_each(|_| log.reopen());
    app.book.open(HERE, "old");
    assert_eq!(app.settle(&mut log), ["page", "changes"]);
}

#[test]
fn what_is_new_and_refused_is_asked_again_after_a_pause_or_when_opened() {
    let mut log = Log::new(3);
    let mut app = App::open(&mut log);
    log.say(CHAT);
    app.book.told(Some(HERE));
    let mut pauses = Vec::new();
    for _ in 0..3 {
        let ask = app.book.asks().remove(0);
        let changed = app.book.failed(&ask.id, Some("No"));
        assert!(changed.chats.contains(&(HERE.into(), CHAT.into())));
        pauses.push(changed.again_ms.unwrap());
        assert!(app.book.asks().is_empty());
        app.book.again();
        assert!(app.book.stand(HERE, CHAT).failed, "until it is answered");
    }
    assert_eq!(pauses, [2_000, 4_000, 8_000]);
    let ask = app.book.asks().remove(0);
    app.book.failed(&ask.id, Some("No"));
    app.book.open(HERE, CHAT);
    assert_eq!(app.settle(&mut log), ["changes"]);
    assert!(!app.book.stand(HERE, CHAT).failed);
    app.shows(&log, 4);
}

/// A computer's log and its copy, and an app that goes between them: whatever comes when, and
/// whatever is refused, in the end the chat is as the log has it.
#[test]
fn whatever_happens_the_chat_is_the_logs_in_the_end() {
    let walks = std::env::var("VENDETTA_TEST_LOG_WALKS").map_or(1_000, |n| n.parse().unwrap());
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % below
    };
    for walk in 0..walks {
        let mut log = Log::new(next(130) as u64 + 1);
        log.most = [1000, 7][next(2)];
        let mut copy = log.copied();
        let mut app = App::default();
        app.book.connected();
        app.book.open(HERE, CHAT);
        let (mut on_copy, mut told) = (false, true);
        let mut answers: Vec<(String, Option<String>)> = Vec::new();
        for _ in 0..next(120) {
            let stood = [log.stands(), copy.stands()];
            match next(16) {
                0 | 1 => log.say(CHAT),
                2 => log.say(&format!("other {}", log.rev)),
                3 => {
                    let rows = log.rows.iter().filter(|row| row.chat == CHAT).count();
                    log.put(next(rows) as u64 + 1, next(rows) as u64 + 1);
                }
                4 => (0..1 + next(20)).for_each(|_| log.reopen()),
                5 => {
                    // An ID is never used again.
                    let other = log.chats.keys().find(|id| *id != CHAT).cloned();
                    other.into_iter().for_each(|id| log.remove(&id));
                }
                6 | 7 => copy = log.copied(),
                8 => {
                    on_copy = !on_copy;
                    // What was under way is lost.
                    answers.clear();
                    told = true;
                    app.book.connected();
                }
                9 => app.book.close(HERE, CHAT),
                10 => app.book.open(HERE, CHAT),
                11 => app.book.older(HERE, CHAT),
                12 => app.book.again(),
                13 => {
                    let of = next(log.chats.len());
                    let id = log.chats.keys().nth(of).unwrap().clone();
                    if id != CHAT {
                        app.book.open(HERE, &id);
                    }
                }
                _ => {}
            }
            let server = if on_copy { &mut copy } else { &mut log };
            // It is told once, until it asks again.
            if stood[usize::from(on_copy)] != server.stands() && !std::mem::replace(&mut told, true)
            {
                app.book.told(Some(HERE));
            }
            for ask in app.book.asks() {
                told = false;
                let answer = (next(6) > 0).then(|| server.answer(&ask).to_string());
                answers.push((ask.id, answer));
            }
            while !answers.is_empty() && next(3) > 0 {
                let (id, answer) = answers.swap_remove(next(answers.len()));
                match answer {
                    Some(answer) => app.book.answered(&id, &answer),
                    None => app.book.failed(&id, Some("No")),
                };
            }
        }
        let stood = copy.stands();
        copy = log.copied();
        if on_copy && stood != copy.stands() && !told {
            app.book.told(Some(HERE));
        }
        for (id, answer) in answers {
            match answer {
                Some(answer) => app.book.answered(&id, &answer),
                None => app.book.failed(&id, Some("No")),
            };
        }
        app.book.again();
        app.book.open(HERE, CHAT);
        app.settle(if on_copy { &mut copy } else { &mut log });
        let shown = app.book.rows(HERE, CHAT).len();
        let all = log.rows.iter().filter(|row| row.chat == CHAT).count();
        // Rows that got a place above the page come with the older ones.
        assert!(shown >= all.min(25), "walk {walk}: {shown} of {all}");
        app.shows(&log, shown);
        let stand = app.book.stand(HERE, CHAT);
        assert_eq!(
            (stand.more, stand.failed),
            (shown < all, false),
            "walk {walk}"
        );
        let kept: BTreeSet<_> = app.kept().into_iter().collect();
        assert_eq!(kept, log.chats.keys().cloned().collect(), "walk {walk}");
        let held = &app.book.computers[HERE].held;
        for (id, held) in held.iter().filter(|(_, held)| !held.rows.is_empty()) {
            assert!(kept.contains(id), "walk {walk}: {} rows", held.rows.len());
        }
    }
}

#[test]
fn a_refused_ask_waits_for_a_reason_to_go_again() {
    let mut log = Log::new(1);
    let mut app = App::default();
    app.book.open(HERE, CHAT);
    for ask in app.book.asks() {
        app.book.failed(&ask.id, Some("No"));
    }
    assert!(app.book.stand(HERE, CHAT).failed);
    assert!(app.book.asks().is_empty());
    // An answer that says nothing it knows is one too.
    app.book.open(HERE, CHAT);
    let mut asks = app.book.asks().into_iter();
    let ask = asks.find(|ask| ask.action == "page").unwrap();
    app.book.answered(&ask.id, "[]");
    assert!(app.book.stand(HERE, CHAT).failed);
    app.book.connected();
    app.settle(&mut log);
    app.shows(&log, 1);
}

#[test]
fn an_address_whose_chat_is_nowhere_says_it_was_deleted_until_it_is_there() {
    let mut log = Log::new(1);
    let mut app = App::default();
    app.book.connected();
    app.book.open(HERE, "gone");
    let ask = app.book.asks().into_iter().find(|ask| ask.action == "page");
    app.book.failed(&ask.unwrap().id, Some("No"));
    // Which chats there are is asked still.
    assert_eq!(app.book.stand(HERE, "gone"), Stand::default());
    app.book.connected();
    for _ in 0..5 {
        for ask in app.book.asks() {
            match ask.action {
                "page" => app.book.failed(&ask.id, Some("No")),
                _ => app.answer(&mut log, &ask),
            };
        }
    }
    let stand = app.book.stand(HERE, "gone");
    assert!(stand.gone && !stand.failed, "{stand:?}");
    log.say("gone");
    app.told(&mut log);
    app.book.open(HERE, "gone");
    app.settle(&mut log);
    assert!(!app.book.stand(HERE, "gone").gone);
    assert_eq!(app.book.rows(HERE, "gone").len(), 1);
}

#[test]
fn a_chat_is_called_deleted_only_when_the_list_is_known_to_have_every_chat() {
    let mut log = Log::new(1);
    let kept = App::open(&mut log).book.saved();
    log.say("begun since");
    let opened = |connected: bool| {
        let mut book = LogBook::restored(&kept);
        if connected {
            book.connected();
        }
        book.open(HERE, "begun since");
        App {
            book,
            ..App::default()
        }
    };
    let failed = |app: &App| {
        let stand = app.book.stand(HERE, "begun since");
        assert!(stand.failed && !stand.gone, "{stand:?}");
    };
    // The server refuses each, however often it is asked.
    let mut app = opened(true);
    for _ in 0..4 {
        for ask in app.book.asks() {
            app.book.failed(&ask.id, Some("No"));
        }
        failed(&app);
        app.book.again();
        failed(&app);
    }
    // It answers what it is asked of the list, the chat's page alone is refused: it is there.
    let mut app = opened(true);
    let page = |ask: &Ask| ask.action == "page";
    for _ in 0..5 {
        for ask in app.book.asks() {
            if page(&ask) {
                app.book.failed(&ask.id, Some("No"));
            } else {
                app.answer(&mut log, &ask);
            }
        }
    }
    failed(&app);
    // The connection drops after the list was read.
    let mut app = App::open(&mut log);
    app.book.open(HERE, "never");
    let ask = app.book.asks().into_iter().find(page).unwrap();
    app.book.failed(&ask.id, Some("No"));
    let stand = app.book.stand(HERE, "never");
    assert!(stand.failed && !stand.gone, "{stand:?}");
    for ask in app.book.asks() {
        app.book.failed(&ask.id, Some("No"));
    }
    let stand = app.book.stand(HERE, "never");
    assert!(stand.failed && !stand.gone, "{stand:?}");
    // Asked again, the list has all there are and not this one.
    app.book.again();
    let ask = app.book.asks().remove(0);
    let stand = app.book.stand(HERE, "never");
    assert!(stand.failed && !stand.gone, "{stand:?}");
    app.answer(&mut log, &ask);
    let stand = app.book.stand(HERE, "never");
    assert!(stand.gone && !stand.failed, "{stand:?}");
}
