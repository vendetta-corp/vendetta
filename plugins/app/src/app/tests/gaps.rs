//! Holes in what an app holds of a chat, filled by pages of what the server holds: none is taken
//! for filled before it is.
use super::*;
use std::ops::Range;
use vendetta_kit::chat::{Chat, Effect};

/// A chat of messages said a second apart, and an app that holds the first ten.
struct Rig {
    _directory: tempfile::TempDir,
    hub: Arc<Hub>,
    app: App,
    destination: Destination,
    chat: String,
    start: i64,
    phone: Chat,
    /// The message log has the chat.
    logged: bool,
}

impl Rig {
    fn new() -> Self {
        let (directory, hub, mut app) = hub();
        let destination = topic(&mut app);
        let chat = destination.thread.clone().unwrap();
        let mut rig = Self {
            _directory: directory,
            hub,
            app,
            destination,
            chat,
            start: crate::app_devices::now_ms() - 3_600_000,
            phone: Chat::new(),
            logged: false,
        };
        rig.read(0..10);
        rig.connect();
        rig
    }

    fn entries(&self, range: Range<u64>) -> Vec<crate::HistoryEntry> {
        let entry = |at: u64| crate::HistoryEntry {
            source: None,
            owner: at.is_multiple_of(2),
            text: format!("Message {at}"),
            ts_ms: self.start + at as i64 * 1000,
            key: at,
            response: false,
            thinking: false,
            anchor: None,
            origin: None,
            files: Vec::new(),
        };
        range.map(entry).collect()
    }

    /// The transcript is read from `range`'s start on, and goes on before it.
    fn read(&mut self, range: Range<u64>) {
        let goes_on = range.start > 0;
        let entries = self.entries(range);
        self.app.show_history(&self.destination, &entries).unwrap();
        let mut state = self.hub.lock();
        state.set_history_read(&self.chat);
        state.set_history_goes_on(&self.chat, goes_on);
    }

    fn live(&self, at: u64) -> wire::Message {
        let from = [Sender::Agent, Sender::Owner][usize::from(at.is_multiple_of(2))];
        let (ts, of) = (self.start + at as i64 * 1000, Some(self.chat.clone()));
        let (id, text) = ((ts as u64 * 1000).to_string(), format!("Message {at}"));
        let mut message = wire::Message::new(id, of, from, ts, wire::Kind::Text, text);
        crate::app_wire::derive(&mut message);
        message
    }

    /// Message `at` comes as it is said, to the app too if it is `here`.
    fn say(&mut self, at: u64, here: bool) {
        let message = self.live(at);
        if here {
            let seq = self.hub.lock().seq + 1;
            let event = json!({"type": "message", "seq": seq, "message": message});
            self.phone.apply(&event);
        }
        self.hub.lock().push_message(message);
    }

    fn connect(&mut self) -> (Known, Vec<Effect>) {
        let known = self.phone.known_keys(8000).into_iter();
        let known = Known::new(known, crate::app_devices::now_ms());
        let state = self.hub.lock();
        let snapshot = state.snapshot("d", wire::Features::default(), &known);
        let mut frame = wire::frame("snapshot", &snapshot);
        if self.logged {
            frame["topics"][0]["log"] = json!({"worker": "w", "chat": "c"});
        }
        (known, self.phone.apply(&frame))
    }

    /// Connects, and gets what the app asks for, `most` pages at most; how many.
    fn fill(&mut self, most: usize) -> usize {
        let (known, mut effects) = self.connect();
        for pages in 0..most {
            effects.retain(|effect| matches!(effect, Effect::Older { .. }));
            let Some(Effect::Older { topic, before }) = effects.pop() else {
                return pages;
            };
            let page = self.older(topic, before, &known);
            effects = self.phone.apply(&page);
        }
        most
    }

    /// The page an app asks for.
    fn older(&mut self, topic: Option<String>, before: String, known: &Known) -> Value {
        let request = wire::Older {
            request: "r".into(),
            topic,
            before,
            limit: None,
        };
        let hub = self.hub.clone();
        hub.lock().open.insert(1);
        let page = hub.lock().older(1, request);
        let page = page.unwrap_or_else(|| {
            // As the transcript answers it.
            let wanted = hub.lock().wanted_pages().pop().unwrap();
            let end = (wanted.before_ms - self.start + 999) / 1000;
            let end = end.max(0) as u64;
            let entries = self.entries(end.saturating_sub(60)..end);
            self.app.show_page(&wanted, &entries, end > 60).unwrap();
            hub.lock().direct.pop().unwrap().payload
        });
        hub.lock().page_without_known(page, known)
    }

    /// The server starts anew, with none of the chat read.
    fn restarts(&mut self) {
        let mut state = self.hub.lock();
        state.messages.clear();
        state.copies.clear();
        state.epoch.push('+');
    }

    fn lacks(&self, all: u64) -> Vec<u64> {
        let shown = self.phone.list(&self.chat).iter();
        let shown: HashSet<&str> = shown.map(|message| message.text.as_str()).collect();
        let lacks = |at: &u64| !shown.contains(&*format!("Message {at}"));
        (0..all).filter(lacks).collect()
    }
}

/// An app that lost its connection after a page of what it lacked, and then missed more, fills
/// both holes: what it got between them says nothing of the first.
#[test]
fn a_gap_left_half_filled_is_filled_though_more_was_missed_since() {
    for kind in ["entries", "live", "live replies, prompts read"] {
        let mut rig = Rig::new();
        let add = |rig: &mut Rig, range: Range<u64>| {
            for at in range {
                match kind {
                    "live" => rig.say(at, false),
                    "entries" => rig.read(0..at + 1),
                    _ if at % 2 == 0 => rig.read(at..at + 1),
                    _ => rig.say(at, false),
                }
            }
            let chat = rig.chat.clone();
            rig.hub.lock().set_history_goes_on(&chat, false);
        };
        add(&mut rig, 10..150);
        assert_eq!(rig.fill(1), 1);
        assert_eq!(rig.lacks(150), (10..80).collect::<Vec<_>>(), "{kind}");
        add(&mut rig, 150..260);
        rig.fill(30);
        assert_eq!(rig.lacks(260), [0; 0], "{kind}");
        assert_eq!(rig.fill(30), 0, "{kind}: whole now");
    }
}

/// An app got a chat live while its history was unread; the plugin started anew and read the newest
/// part alone, all of which the app holds. What it lacks is from before that.
#[test]
fn what_is_missing_before_the_part_a_server_read_is_asked_for() {
    for (own_first, after) in [(false, 100), (true, 100), (false, 200)] {
        let mut rig = Rig::new();
        let first = 60 + u64::from(own_first);
        if own_first {
            rig.say(60, true);
        }
        let chat = rig.chat.clone();
        rig.hub.lock().set_history_lacking(&chat);
        let topic = {
            let state = rig.hub.lock();
            state.wire_topic(&state.persisted.topics[&chat])
        };
        let seq = rig.hub.lock().seq + 1;
        let unread = json!({"type": "topic", "seq": seq, "topic": topic});
        rig.phone.apply(&unread);
        let all = 60 + after;
        for at in first..all {
            rig.say(at, true);
        }
        rig.restarts();
        rig.phone.apply(&json!({"type": "resynced"}));
        rig.read(all - 60..all);
        rig.fill(30);
        let lacks = rig.lacks(all);
        assert_eq!(lacks, [0; 0], "own first {own_first}, {after} after");
    }
}

/// An app that holds all of a chat, live messages with the entries they stand for, asks for
/// nothing at a new snapshot, from the same server or one that started anew.
#[test]
fn an_app_up_to_date_asks_for_nothing_at_a_new_snapshot() {
    for logged in [false, true] {
        let mut rig = Rig::new();
        rig.logged = logged;
        for at in 10..340 {
            rig.say(at, false);
        }
        rig.read(0..340);
        // It gets each with the entry it stands for.
        rig.phone = Chat::new();
        rig.fill(30);
        while let Some(before) = rig.phone.load_older(Some(&rig.chat)) {
            let page = rig.older(Some(rig.chat.clone()), before, &Known::default());
            rig.phone.apply(&page);
        }
        assert_eq!(rig.lacks(340), [0; 0]);
        let known = rig.phone.known_keys(8000);
        let own = known.iter().filter(|line| {
            let entry = line.split_once("/#").and_then(|(_, id)| id.split_once('+'));
            entry.is_some_and(|(_, live)| !live.is_empty())
        });
        assert!(own.count() > 100, "the owner's go by their entries");
        for _ in 0..3 {
            assert_eq!(rig.fill(30), 0, "logged {logged}");
        }
        rig.restarts();
        rig.read(280..340);
        assert_eq!(rig.fill(30), 0, "logged {logged}, server anew");
        assert_eq!(rig.phone.list(&rig.chat).len(), 340);
    }
}

/// The owner says the same twice, and the second waits as the server starts anew: it is told which
/// entry the first one is, or it would take that for the second's and send the second's too.
#[test]
fn the_same_words_said_twice_show_twice_after_a_restart() {
    for logged in [false, true] {
        let mut rig = Rig::new();
        rig.logged = logged;
        let mut entries = rig.entries(0..10);
        let mut again = |rig: &mut Rig, at: Option<u64>, taken: Option<u64>| {
            if let Some(at) = at {
                let mut message = rig.live(at);
                message.text = "continue".into();
                message.same.clear();
                rig.hub.lock().push_message(message);
            }
            if let Some(taken) = taken {
                let entry = rig.entries(taken..taken + 1).remove(0);
                let text = "continue".into();
                entries.push(crate::HistoryEntry { text, ..entry });
            }
            rig.app.show_history(&rig.destination, &entries).unwrap();
            rig.hub.lock().set_history_read(&rig.chat);
        };
        again(&mut rig, Some(20), Some(60));
        again(&mut rig, Some(100), None);
        rig.connect();
        rig.restarts();
        again(&mut rig, None, Some(400));
        rig.connect();
        let shown = rig.phone.list(&rig.chat).iter();
        let shown = shown.filter(|message| message.text == "continue");
        assert_eq!(shown.count(), 2, "logged {logged}");
    }
}
