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
    /// Rows and chats one answer brings.
    most: usize,
    /// Of a copy: what its computer was seen to have beyond it.
    lacks: u64,
    /// Chats only logs that were lost had, one each.
    lost: Vec<LogChat>,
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

    /// A copy that has nothing yet.
    fn empty() -> Self {
        Self {
            copy: true,
            most: 1000,
            ..Self::default()
        }
    }

    fn stands(&self) -> (String, u64) {
        (self.epoch.clone(), self.rev)
    }

    fn place(&self, rev: u64) -> LogPlace {
        LogPlace {
            epoch: self.epoch.clone(),
            rev,
            seen: self.rev + self.lacks,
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
            let short = after.rev > self.rev || after.seen > self.rev + self.lacks;
            return short.then_some(if self.copy { "behind" } else { "anew" });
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
            // An ID here is its conversation's name and, in a log made anew, which log's it is.
            fleet_key: id.split('#').next().map(str::to_owned),
            ..LogChat::default()
        }
    }

    fn answer(&mut self, ask: &Ask) -> Value {
        let args = &ask.args;
        let chat = args.chat.as_deref().unwrap_or_default();
        match ask.action {
            "computers" => {
                let at = (!self.epoch.is_empty()).then(|| self.place(self.rev));
                json!({"computers": [{"worker": HERE, "name": "Here", "at": at,
                    "earlier": self.lost.len()}]})
            }
            // It has no chat to read.
            _ if self.epoch.is_empty() => Value::Null,
            "chats" => {
                let mut chats: Vec<_> = self.chats.keys().map(|id| self.chat(id)).collect();
                chats.extend(self.lost.iter().cloned());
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
                let limit = args.limit.unwrap().min(200) as usize;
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
                    earlier: Some(self.lost.len() as u32),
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
        self.has(log, count);
        let stand = self.book.stand(HERE, CHAT);
        assert!(stand.read && !stand.catching_up, "{stand:?}");
    }

    fn has(&self, log: &Log, count: usize) {
        let of = |row: &&LogRow| row.chat == CHAT;
        let mut newest: Vec<_> = log.rows.iter().filter(of).collect();
        newest.sort_by_key(|row| (row.n.is_none(), row.n, row.key));
        let newest = newest.split_off(newest.len() - count);
        let brief = |rows: Vec<&LogRow>| -> Vec<_> {
            rows.iter().map(|row| (row.key, row.n, row.rev)).collect()
        };
        assert_eq!(brief(self.book.rows(HERE, CHAT)), brief(newest));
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
    assert_eq!(app.asked, ["computers", "page", "chats", "changes"]);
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
    (log.most, log.lacks) = (200, 20_000);
    for part in 1..=5 {
        for _ in 0..450 {
            log.say(CHAT);
        }
        log.say(&format!("chat {part}"));
        log.lacks -= 451;
        app.told(&mut log);
        let shown = app.book.rows(HERE, CHAT).len();
        app.has(&log, shown);
        assert!(app.book.stand(HERE, CHAT).catching_up);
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

/// The new log has a chat only once its transcript was read, under another ID.
#[test]
fn a_log_made_anew_lists_no_chat_twice() {
    let names = [CHAT, "old", "older"];
    // How many chats the new log has when the app hears of it, and one answer brings.
    for (there, most) in [(0, 1000), (1, 1000), (1, 1), (2, 1), (3, 1), (3, 1000)] {
        let mut log = Log::new(1);
        log.say("old");
        log.say("older");
        let mut app = App::open(&mut log);
        let mut new = Log::new(0);
        (new.epoch, new.most) = ("new".into(), most);
        let unread = names.map(|name| format!("{name}#new"));
        unread[..there].iter().for_each(|id| new.say(id));
        let mut unread = unread[there..].iter();
        app.book.told(Some(HERE));
        for _ in 0..30 {
            for ask in app.book.asks() {
                app.answer(&mut new, &ask);
                let kept = app.book.kept().into_iter();
                let kept: Vec<_> = kept.map(|kept| kept.chat.fleet_key).collect();
                let named: BTreeSet<_> = kept.iter().collect();
                assert_eq!(kept.len(), named.len(), "{there} {most}: {kept:?}");
                if let Some(id) = unread.next() {
                    new.say(id);
                    app.book.told(Some(HERE));
                }
            }
        }
        assert!(app.settle(&mut new).is_empty());
        let kept: BTreeSet<_> = app.kept().into_iter().collect();
        assert_eq!(kept, new.chats.keys().cloned().collect());
        assert!(app.book.rows(HERE, CHAT).is_empty());
    }
}

/// The coordinator has a chat of a log its computer lost; the computer has it no more. No change says
/// so: the app has it while it reads there, and one that is behind changes nothing meanwhile.
#[test]
fn a_chat_only_a_lost_log_had_is_listed_where_that_is_read() {
    let mut log = Log::new(1);
    let mut behind = log.copied();
    log.say("newer");
    let lost = LogChat {
        id: "lost".into(),
        ts: 1,
        ..LogChat::default()
    };
    behind.lost.push(lost);
    let mut app = App::open(&mut log);
    app.book.connected();
    let asked = app.settle(&mut behind);
    assert!(!asked.contains(&"chats"), "{asked:?}");
    assert_eq!(app.kept(), ["newer", CHAT]);
    let mut copy = log.copied();
    copy.lost.clone_from(&behind.lost);
    app.told(&mut copy);
    let listed = ["newer", "lost", CHAT];
    let kept = |app: &App| app.kept().into_iter().collect::<BTreeSet<_>>();
    assert_eq!(kept(&app), listed.map(str::to_owned).into());
    // Once, also over a restart of the app.
    app.book = LogBook::restored(&app.book.saved());
    app.book.connected();
    assert!(!app.settle(&mut copy).contains(&"chats"));
    app.book.connected();
    app.settle(&mut log);
    assert_eq!(app.kept(), ["newer", CHAT]);
    assert!(!app.told(&mut log).contains(&"chats"));
}

/// Which lost logs are read there is as of the changes, not of when the computers were listed.
#[test]
fn a_lost_logs_chats_are_listed_once_whenever_they_come() {
    let mut log = Log::new(1);
    let mut app = App::open(&mut log);
    let mut copy = log.copied();
    app.book.connected();
    app.asked.clear();
    for ask in app.book.asks() {
        app.answer(&mut copy, &ask);
        // The coordinator begins a new copy after the first answer.
        copy.lost = vec![LogChat {
            id: "lost".into(),
            ..LogChat::default()
        }];
    }
    assert_eq!(app.asked, ["computers", "changes"]);
    app.settle(&mut copy);
    assert_eq!(app.kept(), [CHAT, "lost"]);
    // Opened again, it hears of the changes first.
    app.book = LogBook::restored(&app.book.saved());
    app.book.connected();
    app.asked.clear();
    for ask in app.book.asks().iter().rev() {
        app.answer(&mut copy, ask);
    }
    assert_eq!(app.asked, ["changes", "computers"]);
    assert!(!app.settle(&mut copy).contains(&"chats"));
    assert_eq!(app.kept(), [CHAT, "lost"]);
}

/// A page of the list that was read before the changes that came first is older than those.
#[test]
fn a_late_page_of_the_list_takes_back_no_change() {
    let mut log = Log::new(1);
    let mut app = App::default();
    app.book.connected();
    let ask = app.book.asks().remove(0);
    app.answer(&mut log, &ask);
    let list = app.book.asks().remove(0);
    assert_eq!(list.action, "chats");
    let late = log.answer(&list).to_string();
    log.next();
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    let mut chat = log.chat(CHAT);
    (chat.title, chat.read_n) = (Some("New".into()), 1);
    let changes = LogChanges {
        chats: vec![chat.clone()],
        at: Some(log.place(log.rev)),
        ..LogChanges::default()
    };
    app.book.answered(&ask.id, &json!(changes).to_string());
    app.book.answered(&list.id, &late);
    app.settle(&mut log);
    assert_eq!(app.book.kept()[0].chat, chat);
}

/// A log restored from a copy made earlier has the same IDs, and fewer rows.
#[test]
fn a_log_set_back_shows_its_chats_as_they_are_there() {
    let mut log = Log::new(1);
    let mut back = log.clone();
    log.say(CHAT);
    let mut app = App::open(&mut log);
    assert_eq!(app.book.kept()[0].chat.n, 2);
    back.epoch = "back".into();
    app.told(&mut back);
    assert_eq!(app.book.kept()[0].chat.n, 1);
    app.shows(&back, 1);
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
        // Whether that computer's log can be read at all is asked, and nothing more.
        assert_eq!(app.settle(&mut log), ["computers"]);
        app.book.again();
        assert!(app.book.stand(HERE, CHAT).failed, "until it is answered");
    }
    assert_eq!(pauses, [2_000, 4_000, 8_000]);
    let ask = app.book.asks().remove(0);
    app.book.failed(&ask.id, Some("No"));
    app.book.open(HERE, CHAT);
    assert_eq!(app.settle(&mut log), ["computers", "changes"]);
    assert!(!app.book.stand(HERE, CHAT).failed);
    app.shows(&log, 4);
}

/// The coordinator lists a computer once it is linked, and its copy may have nothing yet.
#[test]
fn a_computer_listed_before_its_copy_has_anything_is_asked_about_again() {
    let mut log = Log::new(1).copied();
    for late in [false, true] {
        let mut app = App::default();
        app.book.connected();
        app.book.open(HERE, CHAT);
        let mut asks = app.book.asks();
        let ask = asks.remove(0);
        let empty = Log::empty().answer(&ask).to_string();
        asks.iter()
            .for_each(|ask| drop(app.answer(&mut Log::empty(), ask)));
        // The first batch comes before the answer, or after it.
        if late {
            app.book.told(Some(HERE));
        }
        app.book.answered(&ask.id, &empty);
        if !late {
            app.settle(&mut Log::empty());
            app.book.told(Some(HERE));
        }
        app.settle(&mut log);
        assert_eq!(app.kept(), [CHAT], "{late}");
        log.say(CHAT);
        app.told(&mut log);
        app.shows(&log, log.rows.len());
    }

    // Refused, it is asked again too.
    let mut app = App::default();
    let ask = app.book.asks().remove(0);
    app.book.failed(&ask.id, None);
    app.book.again();
    app.settle(&mut log);
    assert_eq!(app.kept(), [CHAT]);
}

/// One computer's log can't be read, the others' can.
#[test]
fn a_computer_that_cannot_be_read_hides_no_other_and_is_asked_about_again() {
    let mut log = Log::new(1);
    let mut app = App::default();
    let pauses = [0, 1].map(|_| {
        let ask = app.book.asks().remove(0);
        let mut answer = log.answer(&ask);
        let computers = answer["computers"].as_array_mut().unwrap();
        computers.push(json!({"worker": "broken", "failed": true}));
        let changed = app.book.answered(&ask.id, &answer.to_string());
        app.settle(&mut log);
        assert_eq!(app.kept(), [CHAT]);
        app.book.again();
        changed.again_ms
    });
    assert_eq!(pauses, [Some(2_000), Some(4_000)]);
    assert_eq!(app.book.unreadable(), ["an unknown computer"]);
}

/// What was read of it before stays, and the changes say when it can be read again.
#[test]
fn a_computer_that_can_no_longer_be_read_says_so_until_it_can() {
    let mut log = Log::new(2);
    let mut app = App::open(&mut log);
    app.book.connected();
    let mut asks = app.book.asks();
    app.answer(&mut log, &asks.remove(1));
    let listed = json!({"computers": [{"worker": HERE, "name": "Here", "failed": true}]});
    let changed = app.book.answered(&asks[0].id, &listed.to_string());
    assert!(changed.list);
    assert_eq!(app.book.unreadable(), ["Here"]);
    let refused = app.book.asks().remove(0);
    assert_eq!(refused.action, "changes");
    assert!(app.book.failed(&refused.id, None).again_ms.is_some());
    assert!(app.book.stand(HERE, CHAT).failed);
    assert_eq!(app.book.rows(HERE, CHAT).len(), 2);
    log.say(CHAT);
    app.book.again();
    let ask = app.book.asks().remove(0);
    assert!(app.answer(&mut log, &ask).list);
    assert!(app.book.unreadable().is_empty());
    app.shows(&log, 3);

    // It breaks while it is followed: the computers are asked for again, which says so.
    log.say(CHAT);
    app.book.told(Some(HERE));
    let refused = app.book.asks().remove(0);
    assert_eq!(refused.action, "changes");
    app.book.failed(&refused.id, Some("The log can't be read"));
    let ask = app.book.asks().remove(0);
    assert_eq!(ask.action, "computers");
    assert!(app.book.answered(&ask.id, &listed.to_string()).list);
    assert_eq!(app.book.unreadable(), ["Here"]);
    // Known, it is not asked about at each refusal.
    app.book.again();
    let refused = app.book.asks().remove(0);
    app.book.failed(&refused.id, Some("The log can't be read"));
    assert!(app.book.asks().is_empty());

    // Another server has no such computer: it can't tell.
    app.book.refresh();
    let ask = app.book.asks().remove(0);
    let none = json!({"computers": []}).to_string();
    assert!(app.book.answered(&ask.id, &none).list);
    assert!(app.book.unreadable().is_empty());
    assert_eq!(app.kept(), [CHAT]);
}

/// Someone reading far up in a chat stays there while it is read again: what is shown goes at once,
/// for rows that reach as far up.
#[test]
fn a_chat_read_again_keeps_the_readers_place() {
    // Closed meanwhile, or in the background for more changes than the log can tell apart.
    for (new, anew) in [(10, false), (800, false), (800, true), (2_000, true)] {
        let mut log = Log::new(130);
        let mut app = App::open(&mut log);
        app.book.older(HERE, CHAT);
        app.settle(&mut log);
        let read = app.book.rows(HERE, CHAT).len();
        assert_eq!(read, 100);
        app.book.close(HERE, CHAT);
        (0..new).for_each(|_| log.say(CHAT));
        if anew {
            log.epoch = "another".into();
        }
        app.told(&mut log);
        app.book.open(HERE, CHAT);
        let mut refused = false;
        loop {
            let asks = app.book.asks();
            if asks.is_empty() && !refused {
                break;
            }
            refused = false;
            for ask in asks {
                // Refused once, it goes on after a pause.
                let changed = if ask.args.before == Some(new + 81) && !app.asked.contains(&"no") {
                    app.asked.push("no");
                    refused = true;
                    app.book.failed(&ask.id, Some("No"))
                } else {
                    app.answer(&mut log, &ask)
                };
                assert_eq!(changed.again_ms.is_some(), refused);
                assert_eq!(changed.say, None, "the reader did not ask for these");
                let shown = app.book.rows(HERE, CHAT).len();
                assert!(shown == read || shown >= read + new as usize, "{shown}");
                let stand = app.book.stand(HERE, CHAT);
                assert!(stand.read && stand.more && stand.jumped == 0);
                assert_eq!(stand.catching_up, shown == read, "{stand:?}");
            }
            if refused {
                assert!(app.book.asks().is_empty());
                app.book.again();
            }
        }
        let shown = app.book.rows(HERE, CHAT).len();
        assert!((read + new as usize..read + new as usize + 50).contains(&shown));
        app.shows(&log, shown);
    }
}

#[test]
fn a_chat_far_behind_shows_its_newest_rows_and_says_so() {
    let mut log = Log::new(60);
    let mut app = App::open(&mut log);
    app.book.close(HERE, CHAT);
    (0..2_001).for_each(|_| log.say(CHAT));
    app.told(&mut log);
    app.book.open(HERE, CHAT);
    app.settle(&mut log);
    app.shows(&log, 50);
    assert_eq!(app.book.stand(HERE, CHAT).jumped, 1);
    // Again, while it is open and the reader was told of the last.
    (0..2_001).for_each(|_| log.say(CHAT));
    log.epoch = "another".into();
    app.told(&mut log);
    app.shows(&log, 50);
    assert_eq!(app.book.stand(HERE, CHAT).jumped, 2);
    app.book.older(HERE, CHAT);
    assert_eq!(app.book.stand(HERE, CHAT).jumped, 0);
    app.settle(&mut log);
    app.shows(&log, 100);
}

/// What the reader asked for while the chat was read again comes after that.
#[test]
fn older_rows_asked_for_while_a_chat_is_read_again_come_then() {
    let mut log = Log::new(200);
    let mut app = App::open(&mut log);
    app.book.close(HERE, CHAT);
    (0..100).for_each(|_| log.say(CHAT));
    app.told(&mut log);
    app.book.open(HERE, CHAT);
    let ask = app.book.asks().remove(0);
    app.answer(&mut log, &ask);
    assert_eq!(app.book.rows(HERE, CHAT).len(), 50);
    app.book.older(HERE, CHAT);
    app.settle(&mut log);
    app.shows(&log, 200);
}

/// The list goes by when a chat last got something: one that gets it meanwhile is on no page.
#[test]
fn a_chat_that_moves_while_the_list_is_read_is_not_taken_for_deleted() {
    for (held, moves_at) in [(false, 1), (true, 1), (false, 2), (true, 2)] {
        let mut log = Log::new(1);
        ["old", "older", "oldest"]
            .iter()
            .for_each(|chat| log.say(chat));
        log.most = 1;
        let mut app = match held {
            true => App::open(&mut log),
            false => App::default(),
        };
        app.book.open(HERE, CHAT);
        if held {
            log.epoch = "another".into();
            app.book.told(Some(HERE));
        }
        let mut pages = 0;
        for _ in 0..20 {
            for ask in app.book.asks() {
                app.answer(&mut log, &ask);
                pages += usize::from(ask.action == "chats");
                if pages == moves_at && ask.action == "chats" {
                    log.say(CHAT);
                    app.book.told(Some(HERE));
                }
                if held {
                    let stand = app.book.stand(HERE, CHAT);
                    assert!(stand.read && !stand.gone, "{stand:?}");
                }
            }
        }
        assert_eq!(app.kept().len(), 4);
        app.shows(&log, 2);
    }
}

/// One let go that is named after all is read again while it is open.
#[test]
fn an_open_chat_that_comes_back_is_read() {
    let mut log = Log::new(3);
    let mut app = App::open(&mut log);
    let rows = log.rows.clone();
    log.remove(CHAT);
    app.told(&mut log);
    assert!(app.book.stand(HERE, CHAT).gone && app.book.rows(HERE, CHAT).is_empty());
    assert!(app.settle(&mut log).is_empty());
    // Nor does a page asked for before it went bring it back.
    let mut late = App::default();
    late.book.open(HERE, CHAT);
    let asks = late.book.asks();
    let mut had = Log::new(3);
    let page = had.answer(&asks[1]).to_string();
    late.answer(&mut had, &asks[0]);
    let mut without = had.clone();
    without.remove(CHAT);
    late.told(&mut without);
    late.book.answered(&asks[1].id, &page);
    assert!(late.book.stand(HERE, CHAT).gone && late.book.rows(HERE, CHAT).is_empty());
    log.rows = rows;
    log.say(CHAT);
    app.told(&mut log);
    app.shows(&log, 4);
    log.remove(CHAT);
    app.told(&mut log);
    app.book.close(HERE, CHAT);
    assert!(app.book.stand(HERE, CHAT).gone);
}

#[test]
fn a_copy_that_lacks_the_newest_changes_says_so() {
    let mut log = Log::new(2).copied();
    log.lacks = 3;
    let mut app = App::open(&mut log);
    let here = (HERE.to_owned(), CHAT.to_owned());
    assert!(app.book.stand(HERE, CHAT).catching_up);
    // Its last batch, with nothing of this chat.
    (0..3).for_each(|_| log.say("other"));
    log.lacks = 0;
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    assert!(app.answer(&mut log, &ask).chats.contains(&here));
    app.settle(&mut log);
    app.shows(&log, 2);
}

/// A place in a later epoch may have less than one in the epoch before: that ended further on.
#[test]
fn a_place_in_a_later_epoch_is_not_further_on_by_that_alone() {
    let mut log = Log::new(10);
    let first = log.place(10);
    log.reopen();
    (0..3).for_each(|_| log.say(CHAT));
    assert!(earlier(&log.place(5), &first) && !earlier(&first, &first));
    assert!(!earlier(&log.place(10), &first) && !earlier(&log.place(13), &first));
    assert!(earlier(&first, &log.place(13)));
}

/// Rows moved up by one, the changes that say so end just at the oldest here, and the page asked for
/// before ends where that was: the row that came between is in neither.
#[test]
fn earlier_rows_asked_for_before_rows_moved_leave_no_hole() {
    let mut log = Log::new(60);
    let mut app = App::open(&mut log);
    app.book.older(HERE, CHAT);
    let page = app.book.asks().remove(0);
    assert_eq!((page.action, page.args.before), ("page", Some(11)));
    // The rows 6 to 30 move, of which 6 to 11 are told of first.
    log.put(5, 30);
    log.most = 6;
    app.book.told(Some(HERE));
    let changes = app.book.asks().remove(0);
    app.answer(&mut log, &changes);
    let changes = app.book.asks().remove(0);
    app.answer(&mut log, &changes);
    app.answer(&mut log, &page);
    app.settle(&mut log);
    app.shows(&log, 60);
}

/// Rows missing between others, by whatever fault, come when the chat is read again: on the next
/// change, or when it is opened with a gap that was kept on the device.
#[test]
fn a_chat_that_lacks_a_row_is_read_again_once() {
    let mut log = Log::new(120);
    let mut app = App::open(&mut log);
    let lose = |app: &mut App| {
        let held = app.book.held_mut(HERE, CHAT).unwrap();
        held.rows
            .retain(|_, row| ![Some(100), Some(101)].contains(&row.n));
    };
    lose(&mut app);
    log.say(CHAT);
    app.book.told(Some(HERE));
    let ask = app.book.asks().remove(0);
    app.answer(&mut log, &ask);
    // What is here stays shown.
    assert_eq!(app.book.rows(HERE, CHAT).len(), 49);
    let ask = app.book.asks().remove(0);
    assert_eq!((ask.action, ask.args.missing), ("page", Some(2)));
    app.answer(&mut log, &ask);
    app.settle(&mut log);
    app.shows(&log, 100);

    lose(&mut app);
    app.book = LogBook::restored(&app.book.saved());
    app.book.connected();
    app.book.open(HERE, CHAT);
    app.settle(&mut log);
    app.shows(&log, 100);
    // Whole, it is not read again.
    app.book.close(HERE, CHAT);
    app.book.open(HERE, CHAT);
    assert!(app.settle(&mut log).is_empty());
}

fn says_missing(app: &App) -> bool {
    let above = app.book.says(HERE, CHAT, true, false, "").above;
    above.iter().any(|notice| notice.title.contains("missing"))
}

fn pages(asked: &[&str]) -> usize {
    asked.iter().filter(|action| **action == "page").count()
}

#[test]
fn a_gap_of_one_server_goes_once_another_has_the_rows() {
    let mut whole = Log::new(60);
    let mut copy = Log::new(60);
    copy.rows.retain(|row| row.n != Some(40));
    let mut app = App::open(&mut copy);
    assert!(says_missing(&app));
    // One that lacks them too is asked once each time.
    app.book.connected();
    assert_eq!(pages(&app.settle(&mut copy)), 1);
    assert!(says_missing(&app));
    app.book.connected();
    app.settle(&mut whole);
    app.shows(&whole, 60);
    assert!(!says_missing(&app));
}

#[test]
fn a_gap_above_the_rows_a_closed_chat_keeps_is_not_said() {
    let mut log = Log::new(400);
    log.rows.retain(|row| row.n != Some(200));
    let mut app = App::open(&mut log);
    let scroll = |app: &mut App, log: &mut Log| {
        for _ in 0..10 {
            app.book.older(HERE, CHAT);
            app.settle(log);
        }
    };
    assert!(!says_missing(&app));
    scroll(&mut app, &mut log);
    assert!(says_missing(&app));
    app.book.close(HERE, CHAT);
    app.book.open(HERE, CHAT);
    assert!(!says_missing(&app));
    assert_eq!(pages(&app.settle(&mut log)), 0);
    scroll(&mut app, &mut log);
    assert!(says_missing(&app));
}

#[test]
fn a_gap_the_log_has_is_read_for_once_and_said() {
    let mut log = Log::new(60);
    log.rows.retain(|row| row.n != Some(40));
    let mut app = App::open(&mut log);
    assert_eq!(pages(&app.asked), 2);
    assert!(says_missing(&app));
    for _ in 0..3 {
        log.say(CHAT);
        assert_eq!(pages(&app.told(&mut log)), 0);
        app.book.close(HERE, CHAT);
        app.book.open(HERE, CHAT);
        assert_eq!(pages(&app.settle(&mut log)), 0);
    }
    assert!(says_missing(&app));
    // Another one is another matter; and it is said no more once the log has them.
    log.rows.retain(|row| row.n != Some(50));
    app.book.held_mut(HERE, CHAT).unwrap().rows.remove(&50);
    log.say(CHAT);
    assert!(pages(&app.told(&mut log)) > 0);
    log.rows.retain(|row| row.n > Some(50));
    log.epoch = "anew".into();
    app.told(&mut log);
    assert!(says_missing(&app));
    let mut whole = Log::new(60);
    whole.epoch = "whole".into();
    app.told(&mut whole);
    app.shows(&whole, 50);
    assert!(!says_missing(&app));
}

/// A computer's log and its copy, and an app that goes between them: whatever comes when, and
/// whatever is refused, in the end the chat is as the log has it.
#[test]
fn whatever_happens_the_chat_is_the_logs_in_the_end() {
    // One that left a hole where earlier rows were read while rows moved.
    walk_from(12_222_709_478_204_505_553, 1);
    let walks = std::env::var("VENDETTA_TEST_LOG_WALKS").map_or(1_000, |n| n.parse().unwrap());
    walk_from(0x9E37_79B9_7F4A_7C15, walks);
}

fn walk_from(mut seed: u64, walks: usize) {
    let mut next = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % below
    };
    for walk in 0..walks {
        let mut log = Log::new(next(130) as u64 + 1);
        log.most = [1000, 7][next(2)];
        let mut copy = [log.copied(), Log::empty()][next(2)].clone();
        let mut app = App::default();
        app.book.connected();
        app.book.open(HERE, CHAT);
        let (mut on_copy, mut told) = (next(2) == 0, true);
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
                let held = |app: &App| {
                    app.book
                        .rows(HERE, CHAT)
                        .iter()
                        .filter_map(|row| row.n)
                        .min()
                };
                let from = held(&app);
                match answer {
                    Some(answer) => app.book.answered(&id, &answer),
                    None => app.book.failed(&id, Some("No")),
                };
                // Whoever reads there stays there, but for rows that change places one by one.
                let to = held(&app).unwrap_or(u64::MAX);
                assert!(
                    from.is_none_or(|from| to <= from + 10),
                    "walk {walk}: {from:?} {to}"
                );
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
        let is_open = app.book.computers.get(HERE);
        let is_open = is_open.is_some_and(|here| here.held.get(CHAT).is_some_and(|held| held.open));
        match is_open && next(2) == 0 {
            true => app.book.told(Some(HERE)),
            false => app.book.open(HERE, CHAT),
        }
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
    let asks = app.book.asks();
    let stand = app.book.stand(HERE, "never");
    assert!(stand.failed && !stand.gone, "{stand:?}");
    for ask in &asks {
        app.answer(&mut log, ask);
    }
    let stand = app.book.stand(HERE, "never");
    assert!(stand.gone && !stand.failed, "{stand:?}");
}

const ANA: &str = "person:ana";

/// This computer's log, and that of a person who shares chats or of a group kept elsewhere, as the
/// server has both.
struct Two {
    here: Log,
    theirs: Log,
    /// Whose `theirs` is.
    who: &'static str,
    /// What `computers` says of it.
    person: Value,
    partly: bool,
}

impl Two {
    /// A chat of the same ID in each, the person's with more rows.
    fn new() -> Self {
        Self::of(ANA)
    }

    fn of(who: &'static str) -> Self {
        let theirs = Log::new(4);
        Self {
            here: Log::new(2),
            who,
            person: json!({"worker": who, "name": "ana", "at": theirs.place(theirs.rev), "earlier": 0}),
            theirs,
            partly: false,
        }
    }

    fn settle(&mut self, app: &mut App) -> Changed {
        let mut all = Changed::default();
        app.asked.clear();
        for _ in 0..100 {
            let asks = app.book.asks();
            if asks.is_empty() {
                return all;
            }
            for ask in asks {
                app.asked.push(ask.action);
                let is_theirs = ask.args.worker.as_deref() == Some(self.who);
                let changed = if is_theirs && self.person["at"].is_null() {
                    app.book.failed(&ask.id, Some("ana is away"))
                } else {
                    let log = if is_theirs {
                        &mut self.theirs
                    } else {
                        &mut self.here
                    };
                    let mut answer = log.answer(&ask);
                    if ask.action == "computers" {
                        assert!(ask.args.people);
                        answer["partly"] = json!(self.partly);
                        let computers = answer["computers"].as_array_mut().unwrap();
                        computers.extend(Some(self.person.clone()).filter(|of| !of.is_null()));
                    }
                    app.book.answered(&ask.id, &answer.to_string())
                };
                all.list |= changed.list;
                all.chats.extend(changed.chats);
                all.gone.extend(changed.gone);
            }
        }
        panic!("it asks on and on: {:?}", app.asked);
    }

    fn open(&mut self) -> App {
        let mut app = App::default();
        app.book.connected();
        app.book.open(HERE, CHAT);
        app.book.open(self.who, CHAT);
        self.settle(&mut app);
        app
    }
}

fn counts(app: &App) -> (usize, usize) {
    let rows = |worker| app.book.rows(worker, CHAT).len();
    (rows(HERE), rows(ANA))
}

fn of_ana() -> BTreeSet<(String, String)> {
    BTreeSet::from([(ANA.into(), CHAT.into())])
}

#[test]
fn a_shared_chat_is_read_beside_an_own_one_of_the_same_id_and_never_saved() {
    let mut logs = Two::new();
    let mut app = logs.open();
    assert_eq!(counts(&app), (2, 4));
    let listed = app.book.list("ana", true).chats;
    assert_eq!((listed.len(), &*listed[0].worker), (1, ANA));
    logs.theirs.say(CHAT);
    app.book.told(Some(ANA));
    logs.settle(&mut app);
    assert_eq!(counts(&app), (2, 5));

    app.book.close(ANA, CHAT);
    let saved = app.book.saved();
    assert!(!saved.contains("ana"), "it is on the device");
    let mut again = App {
        book: LogBook::restored(&saved),
        ..App::default()
    };
    assert_eq!((counts(&again), again.kept().len()), ((2, 0), 1));
    // It is read again from there.
    again.book.connected();
    again.book.open(ANA, CHAT);
    logs.settle(&mut again);
    assert_eq!((counts(&again), again.kept().len()), ((2, 5), 2));
}

#[test]
fn a_group_kept_elsewhere_is_read_as_a_log_of_its_own_and_ends_with_it() {
    const GROUP: &str = "group:planning";
    let mut logs = Two::of(GROUP);
    // A row that this person is not shown.
    logs.theirs.rows.remove(1);
    let mut app = logs.open();
    let rows = |app: &App| app.book.rows(GROUP, CHAT).len();
    assert_eq!((app.book.rows(HERE, CHAT).len(), rows(&app)), (2, 3));
    assert_eq!(pages(&app.asked), 2, "a hidden row is not looked for");
    let says = app.book.says(GROUP, CHAT, true, false, "");
    assert!(says.above.is_empty(), "nor told of");
    // It is on the device, for while its host is away.
    let saved = app.book.saved();
    assert_eq!(LogBook::restored(&saved).rows(GROUP, CHAT).len(), 3);

    // Its host is away: what was read stays, and no computer's log is called unreadable.
    logs.person = json!({"worker": GROUP, "name": "", "as_of": 7, "failed": true, "earlier": 0});
    app.book.refresh();
    assert!(logs.settle(&mut app).gone.is_empty());
    assert_eq!(rows(&app), 3);
    assert!(app.book.unreadable().is_empty());

    // The person is no longer in it.
    logs.person = Value::Null;
    app.book.refresh();
    let gone = BTreeSet::from([(GROUP.into(), CHAT.into())]);
    assert_eq!(logs.settle(&mut app).gone, gone);
    assert_eq!((app.book.rows(HERE, CHAT).len(), rows(&app)), (2, 0));
    let title = |app: &App| {
        let says = app.book.says(GROUP, CHAT, true, true, "");
        says.instead.unwrap().title
    };
    assert_eq!(title(&app), "You aren't in this group any more");
    let again = LogBook::restored(&app.book.saved());
    assert!(again.rows(GROUP, CHAT).is_empty());

    // So a chat that was on the device says, opened before the group is known to be over.
    let mut app = App {
        book: LogBook::restored(&saved),
        ..App::default()
    };
    app.book.connected();
    app.book.open(GROUP, CHAT);
    logs.settle(&mut app);
    assert_eq!(
        (title(&app), rows(&app)),
        ("You aren't in this group any more".into(), 0)
    );
}

/// Opened first while who keeps it is away, as the server's list of logs says.
#[test]
fn a_group_opened_while_it_cannot_be_reached_says_so_and_is_read_once_it_can() {
    for group in [LOG_OF_GROUPS, "group:planning"] {
        let mut logs = Two::of(group);
        let there = logs.person.clone();
        logs.person = json!({"worker": group, "failed": true, "earlier": 0});
        let mut app = logs.open();
        let says = app.book.says(group, CHAT, true, true, "").instead.unwrap();
        assert_eq!(says.title, "The group can't be reached");
        assert!(says.hint.is_some() && !says.again && !says.loading);
        assert_eq!(app.book.rows(group, CHAT).len(), 0);

        // Nobody opens it again: the list is asked for after a pause, or as the server tells.
        logs.person = there;
        match group == LOG_OF_GROUPS {
            true => app.book.again(),
            false => app.book.told(Some(group)),
        }
        logs.settle(&mut app);
        assert_eq!(app.book.rows(group, CHAT).len(), 4, "{group}");
        assert_eq!(app.book.says(group, CHAT, true, false, "").instead, None);
    }
}

#[test]
fn what_a_person_shared_goes_once_they_share_nothing_and_not_before() {
    let mut logs = Two::new();
    let mut app = logs.open();
    let there = logs.person.clone();
    // Away, or not asked at all: what is here stays, as of then.
    logs.person = json!({"worker": ANA, "name": "ana", "as_of": 7, "failed": true, "earlier": 0});
    app.book.refresh();
    let changed = logs.settle(&mut app);
    assert_eq!((counts(&app), changed.gone.len()), ((2, 4), 0));
    assert_eq!(app.book.stand(ANA, CHAT).as_of, Some(7));
    assert_eq!(
        app.book.list("", true).above,
        None,
        "nobody's being away is said"
    );
    (logs.person, logs.partly) = (Value::Null, true);
    app.book.refresh();
    // It is asked again.
    let ask = app
        .book
        .asks()
        .into_iter()
        .find(|ask| ask.action == "computers");
    let answer = json!({"computers": [], "partly": true}).to_string();
    let changed = app.book.answered(&ask.unwrap().id, &answer);
    assert!(changed.again_ms.is_some());
    assert_eq!((counts(&app), changed.gone.len()), ((2, 4), 0));

    // Back, and then no more: gone, also with an answer on its way.
    (logs.person, logs.partly) = (there, false);
    app.book.connected();
    logs.settle(&mut app);
    logs.theirs.say(CHAT);
    app.book.told(Some(ANA));
    let late = app.book.asks().remove(0);
    let late = (late.id.clone(), logs.theirs.answer(&late).to_string());
    logs.person = Value::Null;
    app.book.refresh();
    let changed = logs.settle(&mut app);
    assert_eq!((&changed.gone, &changed.chats), (&of_ana(), &of_ana()));
    assert!(changed.list);
    app.book.answered(&late.0, &late.1);
    assert_eq!((counts(&app), app.kept().len()), ((2, 0), 1));
    let says = app.book.says(ANA, CHAT, true, true, "");
    let title = says.instead.unwrap().title;
    assert_eq!(title, "This chat is no longer shared with you");

    // Shared again while it is open, it is read again.
    logs.person = json!({"worker": ANA, "name": "ana", "at": logs.theirs.place(5), "earlier": 0});
    app.book.told(Some(ANA));
    logs.settle(&mut app);
    assert_eq!(counts(&app), (2, 5));
    // Closed, nothing is left of it.
    app.book.close(ANA, CHAT);
    logs.person = Value::Null;
    app.book.refresh();
    assert_eq!(logs.settle(&mut app).gone, of_ana());
    assert_eq!((counts(&app), app.kept().len()), ((2, 0), 1));
}

#[test]
fn what_a_person_shares_has_its_limits_and_their_refusal_is_not_the_owners() {
    let mut logs = Two::new();
    let mut app = logs.open();
    // A listing of theirs that is refused says nothing above the owner's chats.
    app.book.close(ANA, CHAT);
    let saved = app.book.saved();
    let mut again = App {
        book: LogBook::restored(&saved),
        ..App::default()
    };
    again.book.connected();
    let mut refused = 0;
    for _ in 0..10 {
        for ask in again.book.asks() {
            let is_theirs = ask.args.worker.as_deref() == Some(ANA);
            if is_theirs && ask.action == "chats" {
                refused += 1;
                again.book.failed(&ask.id, Some("no longer shared"));
                continue;
            }
            let log = if is_theirs {
                &mut logs.theirs
            } else {
                &mut logs.here
            };
            let mut answer = log.answer(&ask);
            if ask.action == "computers" {
                let computers = answer["computers"].as_array_mut().unwrap();
                computers.push(logs.person.clone());
            }
            again.book.answered(&ask.id, &answer.to_string());
        }
    }
    assert!(refused > 0);
    assert_eq!(again.book.list("", true).above, None);

    // However often there is more, or all is new, it is asked for only so often in a row.
    for anew in [false, true] {
        let mut app = logs.open();
        app.book.told(Some(ANA));
        let mut asked = 0;
        for round in 0..=1_000 {
            assert!(round < 1_000, "it asks on and on");
            let asks = app.book.asks();
            if asks.is_empty() {
                break;
            }
            for ask in asks {
                let is_theirs = ask.args.worker.as_deref() == Some(ANA);
                let log = if is_theirs {
                    &mut logs.theirs
                } else {
                    &mut logs.here
                };
                let mut answer = log.answer(&ask);
                if ask.action == "computers" {
                    let computers = answer["computers"].as_array_mut().unwrap();
                    computers.push(logs.person.clone());
                }
                if is_theirs && ask.action == "changes" {
                    asked += 1;
                    answer = match anew {
                        true => json!({"anew": true}),
                        false => {
                            let at = logs.theirs.place(100 + asked);
                            json!({"rows": [], "chats": [], "gone": [], "at": at, "more": true})
                        }
                    };
                }
                app.book.answered(&ask.id, &answer.to_string());
            }
        }
        assert!((2..=200).contains(&asked), "{asked}");
        assert_eq!(counts(&app).0, 2, "the owner's own chat is read");
    }
}
