//! Tests for messages typed to a harness whose records name none, read from agy's transcripts:
//! each is the record that surely has it, and where that cannot be told, it stays as it was given.

use super::*;
use crate::agents::message_log::{Sending, given, inbox};
use vendetta_harness::native::StoredRow;
use vendetta_harness::{fallback_id, hash_bytes};
use vendetta_harness_agy::Agy;
use vendetta_layers_testing::MATCHED;
use vendetta_message_log::State;

/// A conversation of agy's, and the agent that has it.
struct Typing {
    desk: Desk,
    agy: Served,
    agent: (Agent, String),
    path: PathBuf,
}

/// A message: its text, whether it is a record's, whether one given is it, and its state.
type Seen = (String, bool, bool, State);

impl Typing {
    fn new(name: &str) -> Self {
        vendetta_layers_testing::serve();
        let desk = Desk::new(name);
        let home = desk.folder.path();
        desk.instance.set_var("HOME", home);
        let logs = format!(".gemini/antigravity-cli/brain/{SESSION}/.system_generated/logs");
        let path = home.join(logs).join("transcript_full.jsonl");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        // Its hook's record names its folder, as the index does later.
        let state = home.join("state/vendetta");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join(format!("7-{SESSION}.json")), r#"{"cwd": "/w"}"#).unwrap();
        let pid = std::process::id();
        let agent = crate::agents::prompts::session_agent(MATCHED, pid, SESSION).unwrap();
        Self {
            desk,
            agy: Served::unguarded(&Agy),
            agent: (agent, crate::agents::discovery::process_start(pid)),
            path,
        }
    }

    fn keeper(&self) -> Keeper {
        let mut keeper = self.desk.keeper();
        // It has no bridge that could be asked.
        keeper.asks = |_, _| None;
        let mut target = keeper.targets.remove(&super::key()).unwrap();
        target.path = Some(self.path.clone());
        keeper.targets.insert(key(), target);
        given::open(true);
        inbox::opened(&keeper.log);
        keeper
    }

    fn give(&self, keeper: &mut Keeper, text: &str) {
        let (agent, start) = &self.agent;
        let given = Sending::default().give(agent, start, text).unwrap();
        assert!(given.is_some());
        keeper.take_given().unwrap();
    }

    /// agy takes in a prompt `after` seconds from now.
    fn prompt(&self, step: u64, after: i64, text: &str) {
        let content = format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>");
        self.record(
            step,
            after,
            json!({"type": "USER_INPUT", "source": "USER_EXPLICIT",
            "status": "DONE", "content": content}),
        );
    }

    /// A record `after` seconds from now, stamped to the second as agy does.
    fn record(&self, step: u64, after: i64, mut record: Value) {
        let at = chrono::Utc::now() + chrono::Duration::seconds(after);
        record["step_index"] = json!(step);
        record["created_at"] = json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        let mut file = fs::File::options().append(true).open(&self.path).unwrap();
        writeln!(file, "{record}").unwrap();
    }

    /// What agy's keeper calls the record of that `line`.
    fn row(&self, line: usize) -> String {
        let all = fs::read(&self.path).unwrap();
        let lines: Vec<&[u8]> = all.split_inclusive(|byte| *byte == b'\n').collect();
        let at: usize = lines[..line].iter().map(|line| line.len()).sum();
        fallback_id("agy", at as u64, hash_bytes(lines[line]))
    }

    fn read(&self, keeper: &mut Keeper) -> Vec<Seen> {
        while keeper.read_on(&self.agy, &key()).unwrap() {}
        let chat = &keeper.chats[&key()].id;
        let page = keeper.log().page(chat, None, 1000).unwrap();
        let rows = page.rows.into_iter().chain(page.waiting);
        rows.filter(|row| row.kind == Kind::Message)
            .map(|row| {
                let (recorded, given) = (row.source.is_some(), row.request.is_some());
                (row.text, recorded, given, row.state.unwrap())
            })
            .collect()
    }

    /// The log has all that the apps' history has.
    fn agrees(&self, keeper: &Keeper) {
        let whole = check::whole(session(&key(), Some(&self.path)));
        let apps = self.agy.history(&whole).unwrap().unwrap();
        let id = &keeper.chats[&key()].id;
        assert_eq!(check::compare(&keeper.log(), id, &apps).unwrap(), None);
    }
}

fn key() -> Key {
    (MATCHED.into(), SESSION.into())
}

fn read(text: &str) -> Seen {
    (text.into(), true, true, State::Read)
}

/// One that came from elsewhere, as typed in the terminal.
fn typed(text: &str) -> Seen {
    (text.into(), true, false, State::Read)
}

fn given(text: &str) -> Seen {
    (text.into(), false, true, State::Given)
}

fn unsure(text: &str) -> Seen {
    (text.into(), false, true, State::MayHaveArrived)
}

#[test]
fn a_typed_message_is_its_record_of_the_same_second_once() {
    let chat = Typing::new("log-matched");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "words");
    chat.read(&mut keeper);
    chat.give(&mut keeper, "words");
    chat.give(&mut keeper, "<b>more</b>\n\nlines  ");
    // One from before it was given is another's.
    let old = typed("words");
    assert_eq!(chat.read(&mut keeper)[0], old);
    chat.prompt(2, 0, "words");
    let all = chat.read(&mut keeper);
    assert_eq!(all[..2], [old.clone(), read("words")]);
    assert_eq!(all[2].3, State::Given);
    chat.prompt(4, 1, "<b>more</b>\n\nlines");
    let all = chat.read(&mut keeper);
    assert_eq!(all.len(), 3);
    assert!(
        all[1..]
            .iter()
            .all(|seen| seen.1 && seen.2 && seen.3 == State::Read)
    );
    assert!(keeper.given.is_empty());

    // A worker after it reads on, and everything stays once.
    drop(keeper);
    let mut keeper = chat.keeper();
    chat.prompt(6, 2, "typed");
    let after = chat.read(&mut keeper);
    assert_eq!(after[..3], all[..]);
    assert_eq!(after[3..], [typed("typed")]);
    chat.agrees(&keeper);
}

#[test]
fn equal_messages_taken_in_as_one_stay_two() {
    let chat = Typing::new("log-matched-equal");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    for text in ["same", "same", "other"] {
        chat.give(&mut keeper, text);
    }
    chat.prompt(2, 0, "same\nsame\nother");
    let all = chat.read(&mut keeper);
    assert_eq!(all[1..], ["same", "same", "other"].map(read));
    // The apps' history has them as the one agy made of them.
    chat.agrees(&keeper);
}

#[test]
fn which_of_two_equal_messages_it_is_is_never_guessed() {
    let chat = Typing::new("log-matched-unsure");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    chat.give(&mut keeper, "same");
    chat.give(&mut keeper, "same");
    chat.prompt(2, 0, "same");
    let all = chat.read(&mut keeper);
    assert_eq!(all[1..], [typed("same"), given("same"), given("same")]);
    // A later prompt has neither: they are waited for no longer.
    chat.prompt(4, 30, "next");
    let all = chat.read(&mut keeper);
    let passed = [typed("same"), unsure("same"), unsure("same"), typed("next")];
    assert_eq!(all[1..], passed);
    assert!(keeper.given.is_empty());
}

#[test]
fn one_an_interrupt_put_back_does_not_wait_forever() {
    let chat = Typing::new("log-matched-back");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    chat.give(&mut keeper, "put back");
    // Sent on from agy's own prompt with other words, right away and later.
    chat.prompt(2, 1, "put back, and more");
    assert_eq!(chat.read(&mut keeper)[2], given("put back"));
    chat.prompt(4, 30, "next");
    let all = chat.read(&mut keeper);
    assert_eq!(all[2..], [unsure("put back"), typed("next")]);
}

/// agy puts what a stopped turn had not read back in its prompt: it is not dropped, and may go yet.
#[test]
fn one_a_stopped_turn_did_not_read_is_not_said_to_be_dropped() {
    let chat = Typing::new("log-matched-stopped");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    chat.give(&mut keeper, "put back");
    let given = chrono::Utc::now().timestamp_millis();
    let stop = json!({"type": "PLANNER_RESPONSE", "source": "MODEL", "status": "CANCELED"});
    chat.record(2, 1, stop);
    chat.read(&mut keeper);
    let id = &keeper.chats[&key()].id;
    let is_noticed = keeper.log().noticed_after(id, "interrupted", given);
    assert!(is_noticed.unwrap());
    keeper.follow_given().unwrap();
    let open = &keeper.given[&key()].open;
    assert!(
        open[0].stopped.is_none(),
        "nothing counts down to dropping it"
    );
    // Sent on as it was, it is its record.
    chat.prompt(3, 30, "put back");
    assert_eq!(chat.read(&mut keeper)[1..], [read("put back")]);
}

#[test]
fn a_message_whose_tabs_agy_made_spaces_is_its_record() {
    let chat = Typing::new("log-matched-tabs");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    let code = "func main() {\r\n\tif a {\n\t\tb()\n\t}\n}";
    chat.give(&mut keeper, code);
    chat.prompt(2, 0, "func main() {\n    if a {\n        b()\n    }\n}");
    assert_eq!(chat.read(&mut keeper)[1..], [read(code)]);
    chat.agrees(&keeper);
    // One of nothing that can be told is no message's.
    chat.give(&mut keeper, "next");
    chat.prompt(4, 1, "\u{7}");
    assert_eq!(chat.read(&mut keeper).last().unwrap(), &given("next"));
}

#[test]
fn one_pasted_right_behind_those_esc_put_back_leaves_each_its_row() {
    let chat = Typing::new("log-matched-behind");
    let _entered = chat.desk.instance.enter();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    let sent = ["queued A", "queued B", "third from the app"];
    for text in sent {
        chat.give(&mut keeper, text);
    }
    chat.prompt(2, 1, "queued A\nqueued Bthird from the app");
    assert_eq!(chat.read(&mut keeper)[1..], sent.map(read));
    chat.agrees(&keeper);
    assert!(keeper.given.is_empty());
}

/// Its words alone would tie the first and leave the second as one that may have arrived.
#[test]
fn after_a_restart_each_is_the_row_its_ended_agents_keeper_noted() {
    let mut chat = Typing::new("log-matched-noted");
    let run = chat.desk.folder.path().join("run");
    chat.desk.instance.set_var("XDG_RUNTIME_DIR", run);
    let _entered = chat.desk.instance.enter();
    chat.agent.0 = crate::agents::prompts::session_agent(MATCHED, u32::MAX, SESSION).unwrap();
    chat.agent.0.headless = true;
    chat.agent.1 = "99".into();
    let mut keeper = chat.keeper();
    chat.prompt(0, -60, "go");
    chat.read(&mut keeper);
    let ids = ["first", "second"].map(|text| {
        let taken = inbox::accept(&key(), text, text, &super::given::kept(false)).unwrap();
        let (agent, start) = &chat.agent;
        let id = Sending::kept(taken, false).give(agent, start, "").unwrap();
        keeper.take_given().unwrap();
        id.unwrap()
    });
    // Both were held for longer than a typed one is waited for.
    chat.prompt(2, 30, "first");
    chat.prompt(4, 31, "second");
    let rows = [(&ids[0], 1), (&ids[1], 2)].map(|(id, line)| StoredRow {
        id: id.clone(),
        row: chat.row(line),
        part: 0,
    });
    let noted = super::given::noted(&chat.agent, Vec::new(), rows.into());
    drop(keeper);
    given::open(false);
    inbox::expected();
    let mut keeper = chat.keeper();
    keeper.targets.get_mut(&key()).unwrap().live = false;
    crate::terminals::headless::tend();
    assert!(!noted.exists());
    assert_eq!(chat.read(&mut keeper)[1..], ["first", "second"].map(read));
}
