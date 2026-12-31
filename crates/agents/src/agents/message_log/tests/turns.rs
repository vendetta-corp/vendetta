//! Tests for what came of a group's turn, by the log alone.

use super::given::kept;
use super::*;
use crate::agents::group_members::{self, Groups, Membership};
use crate::agents::message_log::{
    inbox,
    turns::{self, Came},
};
use vendetta_message_log::{Content, Entry, Source, State};
use vendetta_protocol::{
    group_prompt::{self, From, Prompt},
    logged_key,
    prompt_lines::Own,
    rpc::groups::{Place, TurnEnd},
};

const TURN: &str = "7c1f09ab52e6d344";
const LATER: &str = "8c1f09ab52e6d344";

fn prompt(turn: &str) -> String {
    group_prompt::write(&Prompt {
        harness: "claude".into(),
        turn: turn.into(),
        title: "Plan".into(),
        members: vec!["API".into(), "App".into()],
        entries: vec![group_prompt::Entry {
            from: From::Owner,
            to_you: true,
            at: "14:05".into(),
            reply_to: None,
            attached: 0,
            files: Vec::new(),
            cut: false,
            text: "words".into(),
        }],
        ..Prompt::default()
    })
}

fn conversation() -> String {
    logged_key(&key().0, SESSION)
}

/// A row that the harness's transcript has.
fn entry(id: &str, kind: Kind, text: &str, data: Value) -> Entry {
    Entry {
        source: Source {
            id: id.into(),
            part: 0,
        },
        kind,
        request: None,
        content: Content {
            text: text.into(),
            data: (!data.is_null()).then(|| data.to_string()),
            at_ms: 100,
            ..Content::default()
        },
    }
}

fn message(id: &str, text: &str) -> Entry {
    entry(id, Kind::Message, text, Value::Null)
}

fn reply(id: &str) -> Entry {
    entry(id, Kind::Reply, id, Value::Null)
}

fn notice(id: &str, what: &str) -> Entry {
    entry(id, Kind::Notice, "", json!({"what": what}))
}

/// A member's chat, with its keeper.
struct Chat {
    keeper: Keeper,
    id: String,
    desk: Desk,
    _entered: vendetta_instance::Entered,
}

impl Chat {
    fn new(name: &str) -> Self {
        let desk = Desk::new(name);
        let entered = desk.instance.enter();
        let keeper = desk.keeper();
        inbox::opened(&keeper.log);
        let chat = inbox::chat_for(&key(), 1).unwrap();
        keeper.log().put_chat(&chat).unwrap();
        let id = chat.id;
        Self {
            keeper,
            id,
            desk,
            _entered: entered,
        }
    }

    fn write(&self, entries: &[Entry]) {
        self.keeper.log().append(&self.id, entries, None).unwrap();
    }

    /// The turn's own message, given to its harness.
    fn gives(&self, turn: &str) -> i64 {
        inbox::accept(&key(), turn, &prompt(turn), &of("g", 1)).unwrap();
        let mut log = self.keeper.log();
        let row = log.sent(turn).unwrap().unwrap().key;
        log.settle(&self.id, row, State::Given, None).unwrap();
        row
    }
}

fn of(group: &str, no: u32) -> inbox::Kept {
    inbox::Kept {
        group: Some(inbox::GroupTurn {
            group: group.into(),
            no,
        }),
        ..kept(false)
    }
}

fn found(have: &[&str]) -> Option<turns::Turn> {
    let have: Vec<String> = have.iter().map(|part| (*part).to_owned()).collect();
    turns::find(TURN, &conversation(), &have).unwrap()
}

fn came() -> Came {
    let found = found(&[]).unwrap();
    assert_eq!(found.state, State::Read);
    found.came
}

fn parts(came: &Came) -> Vec<&str> {
    came.replies.iter().map(|reply| &*reply.part).collect()
}

#[test]
fn a_turn_is_found_by_its_id_and_without_one_by_its_prompt() {
    let chat = Chat::new("turn-found");
    assert!(found(&[]).is_none());
    let row = chat.gives(TURN);
    let given = found(&[]).unwrap();
    assert_eq!((given.state, given.unnamed), (State::Given, false));
    assert_eq!(given.of.unwrap().no, 1);
    assert_eq!(given.conversation, Some(conversation()));
    let mut stored = message("stored", "as its harness has it");
    stored.request = Some(TURN.into());
    chat.write(&[stored, reply("answer")]);
    assert_eq!(parts(&came()), ["answer/0"]);

    // Its harness saves no ids.
    chat.keeper.log().erase(&chat.id, row).unwrap();
    let nowhere = found(&[]).unwrap();
    assert_eq!((nowhere.state, nowhere.unnamed), (State::Given, true));
    assert_eq!(nowhere.came, Came::default());
    chat.write(&[message("typed", &prompt(TURN)), reply("late")]);
    assert_eq!(parts(&came()), ["late/0"]);
}

/// Whatever its own row says, and wherever that stands.
#[test]
fn a_turn_whose_row_is_not_read_is_found_by_its_prompt() {
    for (name, state, before) in [
        ("turn-lost-before", State::MayHaveArrived, true),
        ("turn-lost-after", State::MayHaveArrived, false),
        ("turn-lost-given", State::Given, true),
    ] {
        let chat = Chat::new(name);
        let row = chat.gives(TURN);
        let settle = || {
            let mut log = chat.keeper.log();
            log.settle(&chat.id, row, state, None).unwrap();
        };
        if before {
            settle();
        }
        let lost = found(&[]).unwrap();
        let stands = if before { state } else { State::Given };
        assert_eq!((lost.state, lost.came), (stands, Came::default()));
        chat.write(&[message("typed", &prompt(TURN)), reply("first")]);
        if !before {
            settle();
        }
        chat.write(&[reply("later")]);
        let turn = found(&[]).unwrap();
        assert_eq!((turn.state, turn.of.unwrap().no), (State::Read, 1));
        assert_eq!(parts(&turn.came), ["first/0", "later/0"], "{name}");
        assert!(!turn.came.next && !turn.came.own_chat, "{name}");
        chat.write(&[message("next", "words"), reply("not its")]);
        assert_eq!(parts(&came()), ["first/0", "later/0"], "{name}");
    }
}

#[test]
fn a_turn_is_found_in_a_log_made_anew() {
    let chat = Chat::new("turn-anew");
    chat.write(&[
        message("other", &prompt(LATER)),
        reply("not its"),
        message("one", &prompt(TURN)),
        reply("its"),
    ]);
    let turn = found(&[]).unwrap();
    assert!(turn.unnamed && turn.of.is_none());
    assert_eq!(parts(&turn.came), ["its/0"]);
}

#[test]
fn a_reply_is_the_turns_until_the_next_message_however_late() {
    let chat = Chat::new("turn-late");
    let interim = entry("on it", Kind::Reply, "on it", json!({"interim": true}));
    chat.write(&[message("one", &prompt(TURN)), interim]);
    assert_eq!(came(), Came::default());
    chat.write(&[
        reply("first"),
        entry("tool", Kind::Tool, "", Value::Null),
        // What Vendetta says to have it go on is no other message.
        message("goes on", &format!("{} go on", Own::UsageLimit.line())),
        reply("later"),
    ]);
    let late = came();
    assert_eq!(parts(&late), ["first/0", "later/0"]);
    assert!(late.replied && !late.next && !late.own_chat);
    chat.write(&[message("next", "words"), reply("not its")]);
    let over = came();
    assert_eq!(parts(&over), ["first/0", "later/0"]);
    assert!(over.next && !over.own_chat);
}

#[test]
fn what_an_agent_says_of_its_move_is_no_reply_of_the_turn_before() {
    let there = |id: &str| message(id, &format!("{} say that you are here", Own::Moved.line()));
    let chat = Chat::new("turn-moved");
    chat.write(&[message("one", &prompt(TURN)), reply("its"), there("moved")]);
    chat.write(&[reply("I am here")]);
    let came_there = came();
    assert_eq!(parts(&came_there), ["its/0"]);
    assert!(came_there.next && came_there.end.is_none());
    // That is not told in its own chat as a turn of the owner's.
    assert!(turns::is_last(&conversation(), TURN).unwrap());
    drop(chat);

    let chat = Chat::new("turn-cut-by-a-move");
    chat.write(&[message("one", &prompt(TURN)), there("moved"), reply("here")]);
    let cut = came();
    assert_eq!(
        (cut.end, cut.replied, cut.own_chat),
        (Some(TurnEnd::Moved), false, false)
    );
}

#[test]
fn an_answer_to_another_message_too_stays_in_the_agents_own_chat() {
    let chat = Chat::new("turn-own-chat");
    chat.write(&[
        message("one", &prompt(TURN)),
        message("steered", "words"),
        reply("to both"),
    ]);
    let before = came();
    assert!(before.own_chat && before.next && before.replies.is_empty());
    drop(chat);

    // One prompt was made of both.
    let chat = Chat::new("turn-own-chat-joined");
    let joined = format!("{}\n\nwords", prompt(TURN));
    chat.write(&[message("one", &joined), reply("to both")]);
    let joined = came();
    assert!(joined.own_chat && !joined.replied && joined.replies.is_empty());
}

#[test]
fn a_turn_ends_with_what_came_last() {
    let chat = Chat::new("turn-ends");
    chat.write(&[message("one", &prompt(TURN))]);
    let mut at = 0;
    let mut then = |what: Entry| {
        at += 1;
        let mut what = what;
        what.source.id = format!("{at}");
        chat.write(&[what]);
        let came = came();
        (came.end, came.replies.len())
    };
    assert_eq!(
        then(notice("", "interrupted")),
        (Some(TurnEnd::Interrupted), 0)
    );
    assert_eq!(then(notice("", "continued")), (None, 0));
    let error = || entry("", Kind::Reply, "words", json!({"error": true}));
    assert_eq!(then(error()), (Some(TurnEnd::Error), 0));
    assert_eq!(then(reply("")), (None, 1));
    // It was sent back to work: that was no last word.
    assert_eq!(then(notice("", "sent_back")), (None, 0));
    assert_eq!(then(reply("")), (None, 1));
    assert_eq!(then(error()), (Some(TurnEnd::Error), 1));
    // Interrupted before the next message, it answered nobody else.
    let next = message("next", "words");
    chat.write(&[next]);
    assert!(!came().own_chat);
}

#[test]
fn a_keeper_gets_the_replies_it_lacks_in_answers_of_a_bounded_size() {
    let chat = Chat::new("turn-bounds");
    let long = |id: &str| entry(id, Kind::Reply, &"\u{e9}".repeat(200 * 1024), Value::Null);
    chat.write(&[
        message("one", &prompt(TURN)),
        long("a"),
        long("b"),
        reply("c"),
    ]);
    let first = found(&[]).unwrap().came;
    assert_eq!(parts(&first), ["a/0", "b/0"]);
    assert!(first.more && first.replies.iter().all(|reply| reply.cut));
    assert!(first.replies[0].text.len() <= 256 * 1024);
    let rest = found(&["a/0", "b/0"]).unwrap().came;
    assert_eq!(parts(&rest), ["c/0"]);
    assert!(!rest.more && !rest.replies[0].cut);
    let none = found(&["c/0", "b/0", "a/0"]).unwrap().came;
    assert!(none.replied && none.replies.is_empty());
}

#[test]
fn a_groups_turn_is_quiet_until_the_next_message_while_its_agent_is_a_member() {
    let chat = Chat::new("turn-quiet");
    let quiet = |until| turns::is_quiet(&conversation(), until);
    let member = |group: &str, no| Membership {
        group: group.into(),
        no,
        keeper: None,
        place: Place::Own {},
        conversation: conversation(),
        process: "p".into(),
        stopped: None,
    };
    let now = chrono::Utc::now().timestamp_millis();
    let later = now + 60_000;
    chat.gives(TURN);
    // Nobody's member.
    assert!(!quiet(later));
    group_members::update(|groups| groups.join(member("g", 2))).unwrap();
    // Another member's turn, of its agent before.
    assert!(!quiet(later));
    group_members::update(|groups| groups.join(member("h", 1))).unwrap();
    assert!(!quiet(later));
    group_members::update(|groups| {
        *groups = Groups::default();
        groups.join(member("g", 1))
    })
    .unwrap();
    assert!(quiet(later));
    let mut agents = [
        json!({"state": "running", "conversation_key": conversation(), "updated_ms": later}),
        json!({"state": "running", "conversation_key": conversation(), "updated_ms": later, "flagged": true}),
        json!({"state": "running", "conversation_key": "other", "updated_ms": later}),
        json!({"state": "running", "conversation_key": conversation(), "updated_ms": later, "quiet": true}),
    ];
    turns::mark_quiet(&mut agents);
    let marks = |agent: &serde_json::Value| (agent["quiet"] == true, agent["quiet_group"] == true);
    assert_eq!(
        agents.each_ref().map(marks),
        [(true, true), (false, false), (false, false), (true, false)]
    );

    // The owner's own message ends that, for what comes after it.
    let mut own = message("own", "words");
    own.content.at_ms = later;
    let mut stored = message("stored", "words");
    stored.request = Some(TURN.into());
    chat.write(&[stored, own]);
    assert!(quiet(later - 1));
    assert!(!quiet(later));
    // A prompt known by its words alone is quiet too, but not with more in it.
    let mut typed = message("typed", &prompt(LATER));
    typed.content.at_ms = later + 1;
    let mut more = message("more", &format!("{}\nwords", prompt(LATER)));
    more.content.at_ms = later + 2;
    chat.write(&[typed, more]);
    assert!(quiet(later + 1));
    assert!(!quiet(later + 2));
    group_members::update(|groups| {
        *groups = Groups::default();
        Ok(())
    })
    .unwrap();
    assert!(!quiet(later + 1));
}

/// The apps get a reply seconds after its turn, when its agent may be at another.
#[test]
fn a_reply_to_a_group_is_quiet_and_the_owners_is_not_whatever_its_agent_does_by_then() {
    let chat = Chat::new("turn-reply-quiet");
    let transcript = chat.desk.folder.path().join("transcript");
    std::fs::write(&transcript, "1").unwrap();
    let read = (transcript.clone(), stamp(&transcript).unwrap());
    ENDS.lock().unwrap().insert(key(), read);
    let at = |id: &str, text: &str, at_ms| {
        let mut row = message(id, text);
        row.content.at_ms = at_ms;
        row
    };
    chat.write(&[
        at("its", &prompt(TURN), 10),
        at("own", "words", 20),
        at("again", &prompt(LATER), 30),
    ]);
    let of = |ts_ms: i64, source: Option<&str>| {
        let source = source.map(str::to_owned);
        Some(vendetta_protocol::relayed::Record {
            ts_ms,
            key: 0,
            source,
        })
    };
    let quiet = |at_ms| turns::are_replies_quiet(&conversation(), &[of(at_ms, None)])[0];
    assert_eq!(quiet(15), None);
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: conversation(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    assert_eq!(
        [15, 25, 35].map(quiet),
        [Some(true), Some(false), Some(true)]
    );

    // A group's prompt that its harness held until the owner was answered is before that answer by
    // its time, and after it in the transcript.
    chat.write(&[at("mine", "words", 40)]);
    let mut answer = reply("answer");
    answer.content.at_ms = 45;
    let mut its = reply("its-answer");
    its.content.at_ms = 50;
    chat.write(&[answer, at("held", &prompt(TURN), 41), its]);
    let both = [of(45, Some("answer/0")), None, of(50, Some("its-answer/0"))];
    let told = turns::are_replies_quiet(&conversation(), &both);
    assert_eq!(told, [Some(false), None, Some(true)]);

    // What the log has not read is waited for once.
    std::fs::write(&transcript, "12").unwrap();
    (chat.desk.instance).set_var("VENDETTA_TEST_GROUP_REPLY_READS_MS", "300");
    let many = vec![of(50, None); 20];
    let began = Instant::now();
    let told = turns::are_replies_quiet(&conversation(), &many);
    assert_eq!(told, vec![Some(false); 20]);
    assert!(began.elapsed() < Duration::from_secs(3), "20 waits");
}

/// A listing may show a turn before the log has read its prompt: the last it has is the group's.
#[test]
fn a_turn_whose_prompt_is_not_read_yet_is_no_groups() {
    let chat = Chat::new("turn-unread");
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: conversation(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    let transcript = chat.desk.folder.path().join("transcript");
    let grows = |text: &str| std::fs::write(&transcript, text).unwrap();
    let reads = || {
        let read = (transcript.clone(), stamp(&transcript).unwrap());
        ENDS.lock().unwrap().insert(key(), read);
    };
    let is_marked = |state: &str| {
        let agent = json!({
            "conversation_key": conversation(), "state": state, "updated_ms": 1_000,
        });
        // Its turn is over, too, when it left work in the background.
        let mut left = agent.clone();
        left["background"] = json!({"jobs": 1, "since_ms": 1});
        let mut agents = [agent, left];
        turns::mark_quiet(&mut agents);
        let [quiet, left] = agents.map(|agent| agent["quiet"] == true);
        (quiet, left)
    };
    // The group's turn, which writes on and on.
    grows("1");
    chat.write(&[message("one", &prompt(TURN))]);
    reads();
    grows("12");
    assert_eq!(is_marked("running"), (true, false));
    assert_eq!(is_marked("idle"), (false, false));
    chat.write(&[reply("its")]);
    reads();
    assert_eq!(is_marked("running"), (true, true));
    assert_eq!(is_marked("idle"), (true, true));

    // The owner's next one, before the log has its prompt and after.
    let is_alerted = || {
        assert_eq!(is_marked("running"), (false, false));
        assert_eq!(is_marked("idle"), (false, false));
    };
    grows("123");
    is_alerted();
    chat.write(&[message("own", "words"), reply("own reply")]);
    reads();
    is_alerted();
}

fn is_listed_quiet(conversation: &str, ended_ms: i64) -> bool {
    let mut listed = [json!({
        "conversation_key": conversation, "state": "idle", "updated_ms": ended_ms,
    })];
    turns::mark_quiet(&mut listed);
    listed[0]["quiet"] == true
}

/// The log may be any time behind a turn that ended: whose it was is in its transcript.
#[test]
fn whose_a_turn_was_waits_for_no_log() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("turn-behind");
    let _entered = desk.instance.enter();
    // A wait for the log would be over at once.
    for limit in ["QUIET", "REPLY"] {
        let limit = format!("VENDETTA_TEST_GROUP_{limit}_READS_MS");
        desk.instance.set_var(&limit, "0");
    }
    let transcript = desk.listed();
    let key = logged_key("fixture", "listed");
    let mut keeper = anew();
    inbox::opened(&keeper.log);
    Desk::until_idle(&mut keeper);
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: key.clone(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let says = |id: &str, role: &str, text: &str, at_ms: i64| {
        let at = chrono::DateTime::from_timestamp_millis(now + at_ms).unwrap();
        let record = json!({"type": "message", "id": id, "timestamp": at.to_rfc3339(),
            "message": {"role": role, "content": [{"type": "text", "text": text}],
                "stopReason": "stop"}});
        let mut file = fs::File::options().append(true).open(&transcript).unwrap();
        writeln!(file, "{record}").unwrap();
    };
    // The alert, the listing, and the reply as the apps read it. The listing may be asked before the
    // harness answered: it says of no turn of the owner's that it is quiet.
    let quiet = |reply: &str, at_ms: i64| {
        let ended_ms = now + at_ms;
        let early = is_listed_quiet(&key, ended_ms);
        let reply = vendetta_protocol::relayed::Record {
            ts_ms: ended_ms,
            key: 0,
            source: Some(format!("{reply}/0")),
        };
        let told = turns::are_replies_quiet(&key, &[Some(reply)]);
        let was = turns::was_quiet(&key, ended_ms);
        assert!(was || !early);
        [was, is_listed_quiet(&key, ended_ms), told[0] == Some(true)]
    };
    let gives = |turn: &str| {
        let member = ("fixture".to_owned(), "listed".to_owned());
        inbox::accept(&member, turn, &prompt(turn), &of("g", 1)).unwrap();
        assert!(inbox::find(turn).unwrap().unwrap().hands_on().unwrap());
    };

    let is_read = || is_read(&("fixture".into(), "listed".into()));
    let reads = |keeper: &mut Keeper| {
        said("fixture", "listed");
        let read = (0..20).any(|_| {
            keeper.step().unwrap();
            is_read()
        });
        assert!(read);
    };

    // The group's turn, of which the log has nothing, then its prompt, then all.
    gives(TURN);
    says("3", "user", &prompt(TURN), 10);
    says("4", "assistant", "its", 20);
    assert!(!is_read());
    assert_eq!(quiet("4", 20), [true; 3]);
    reads(&mut keeper);
    assert_eq!(quiet("4", 20), [true; 3]);
    says("5", "assistant", "its again", 30);
    assert_eq!(quiet("5", 30), [true; 3]);

    // The owner's next, as far behind: all the log has is the group's.
    says("6", "user", "words", 40);
    says("7", "assistant", "the owner's", 50);
    assert!(turns::is_quiet(&key, now + 50), "the log says so");
    assert_eq!(quiet("7", 50), [false; 3]);
    assert_eq!(quiet("5", 30), [true; 3], "the one before stays so");
    // A line that is still being written may be the owner's.
    let whole = fs::read(&transcript).unwrap();
    fs::write(&transcript, [&whole[..], b"{\"type\""].concat()).unwrap();
    assert_eq!(quiet("5", 30), [false; 3]);
    fs::write(&transcript, whole).unwrap();
    reads(&mut keeper);
    assert_eq!(quiet("7", 50), [false; 3]);
}

/// Members of a group whose log has read their transcripts up to now, and reads no more.
struct Behind {
    desk: Desk,
    keeper: Option<Keeper>,
    folder: PathBuf,
    now: i64,
    _entered: vendetta_instance::Entered,
}

impl Behind {
    fn new(name: &str, members: &[&str]) -> Self {
        vendetta_layers_testing::serve();
        let desk = Desk::new(name);
        let entered = desk.instance.enter();
        let folder = desk.folder.path().join("looks");
        fs::create_dir(&folder).unwrap();
        // Nobody waits for the log.
        for limit in ["QUIET", "REPLY"] {
            let limit = format!("VENDETTA_TEST_GROUP_{limit}_READS_MS");
            desk.instance.set_var(&limit, "0");
        }
        let now = chrono::Utc::now().timestamp_millis();
        let mut behind = Self {
            desk,
            keeper: None,
            folder,
            now,
            _entered: entered,
        };
        for member in members {
            behind.begins(member, "here");
        }
        behind.records(members, "here");
        behind.is_read();
        for (no, member) in (1..).zip(members) {
            assert!(turns::is_read(&Self::key(member)));
            group_members::update(|groups| {
                groups.join(Membership {
                    group: "g".into(),
                    no,
                    keeper: None,
                    place: Place::Own {},
                    conversation: Self::key(member),
                    process: "p".into(),
                    stopped: None,
                })
            })
            .unwrap();
            let turn = Self::turn(no);
            let of = ("fixture".to_owned(), (*member).to_owned());
            inbox::accept(&of, &turn, &prompt(&turn), &of_no(no)).unwrap();
            assert!(inbox::find(&turn).unwrap().unwrap().hands_on().unwrap());
        }
        // All that is said comes after the turns were given.
        behind.now = chrono::Utc::now().timestamp_millis();
        (behind.desk.instance).set_var(vendetta_layers_testing::fixture::LOOKS, &behind.folder);
        behind
    }

    /// The log reads all there is.
    fn is_read(&mut self) {
        // One at a time has the log.
        self.keeper = None;
        let keeper = self.keeper.insert(anew());
        inbox::opened(&keeper.log);
        Desk::until_idle(keeper);
    }

    fn key(member: &str) -> String {
        logged_key("fixture", member)
    }

    fn turn(no: u32) -> String {
        format!("{no:016x}")
    }

    fn file(&self, member: &str, folder: &str) -> PathBuf {
        let folder = self.desk.folder.path().join(folder);
        folder.join(format!("1_{member}.jsonl"))
    }

    /// Its transcript in `folder`, as its harness begins it.
    fn begins(&self, member: &str, folder: &str) {
        let file = self.file(member, folder);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let line = json!({"type": "session", "id": member, "cwd": self.desk.folder.path()});
        fs::write(file, format!("{line}\n")).unwrap();
    }

    /// The history names the transcripts of `members` in `folder`.
    fn records(&self, members: &[&str], folder: &str) {
        let entry = |(pid, member): (u32, &&str)| {
            json!({
                "boot": vendetta_protocol_rt::process::boot_id(), "server": "", "pane": "%1",
                "tmux_session": "$1", "provider": "fixture", "pid": pid, "process_start": "99",
                "session_id": member, "state": "idle", "detail": "", "updated_ms": self.now,
                "title": member, "project": "work", "tab": "", "cwd": self.desk.folder.path(),
                "session_file": self.file(member, folder),
            })
        };
        let entries: Vec<_> = (900_000_000..).zip(members).map(entry).collect();
        fs::create_dir_all(history::directory()).unwrap();
        vendetta_layers_testing::write_journal(
            &history::directory().join("journal.json"),
            &json!(entries).to_string(),
        );
    }

    fn writes(&self, member: &str, folder: &str, line: &str) {
        let mut file = fs::File::options();
        let mut file = file.append(true).open(self.file(member, folder)).unwrap();
        writeln!(file, "{line}").unwrap();
    }

    fn says_in(&self, member: &str, folder: &str, role: &str, text: &str, at_ms: i64) {
        let at = chrono::DateTime::from_timestamp_millis(self.now + at_ms).unwrap();
        let record = json!({"type": "message", "id": format!("{role}-{at_ms}"),
            "timestamp": at.to_rfc3339(), "message": {"role": role, "stopReason": "stop",
                "content": [{"type": "text", "text": text}]}});
        self.writes(member, folder, &record.to_string());
    }

    fn says(&self, member: &str, role: &str, text: &str, at_ms: i64) {
        self.says_in(member, "here", role, text, at_ms);
    }

    /// Whether its turn that ended at `at_ms` was quiet, for its alert and then for a listing.
    fn is_quiet(&self, member: &str, at_ms: i64) -> bool {
        let (key, ended_ms) = (Self::key(member), self.now + at_ms);
        let was = turns::was_quiet(&key, ended_ms);
        assert_eq!(is_listed_quiet(&key, ended_ms), was);
        was
    }

    fn looks(&self) -> usize {
        fs::read(self.folder.join("looks")).map_or(0, |looks| looks.len())
    }
}

fn of_no(no: u32) -> inbox::Kept {
    of("g", no)
}

/// However many members the log is behind of, and however slow their harness is.
#[test]
fn a_listing_waits_for_no_harness_and_has_it_read_each_transcript_once() {
    let names: Vec<String> = (1..=6).map(|no| format!("member-{no}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let behind = Behind::new("turn-listing", &names);
    (behind.desk.instance).set_var("VENDETTA_TEST_GROUP_UNREAD_MS", "300");
    for (no, name) in (1..).zip(&names) {
        behind.says(name, "user", &prompt(&Behind::turn(no)), 10);
        behind.says(name, "assistant", "its", 20);
    }
    // The last one's owner asked since.
    behind.says("member-6", "user", "words", 30);
    behind.says("member-6", "assistant", "the owner's", 40);
    let lists = || {
        let agent = |name: &&str| {
            json!({"conversation_key": Behind::key(name), "state": "idle",
                "updated_ms": behind.now + 40})
        };
        let mut agents: Vec<_> = names.iter().map(agent).collect();
        turns::mark_quiet(&mut agents);
        let quiet = agents.iter().map(|agent| agent["quiet"] == true);
        quiet.collect::<Vec<_>>()
    };

    let holds = behind.folder.join("holds");
    fs::write(&holds, "").unwrap();
    let began = Instant::now();
    for _ in 0..20 {
        assert_eq!(lists(), [false; 6]);
    }
    assert!(began.elapsed() < Duration::from_millis(500), "it waited");
    // An alert waits its time, and goes out.
    let key = Behind::key(names[0]);
    assert!(!turns::was_quiet(&key, behind.now + 40));
    // Its other calls are answered meanwhile.
    harness_link::within(Duration::from_secs(1), || ()).expect("no call waits behind these");
    let began = Instant::now();
    while behind.looks() < 6 {
        assert!(began.elapsed() < Duration::from_secs(10), "none is read");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(lists(), [false; 6]);
    assert_eq!(behind.looks(), 6, "each is asked for once");

    fs::remove_file(holds).unwrap();
    let began = Instant::now();
    let all = [true, true, true, true, true, false];
    while lists() != all {
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", lists());
        assert!(!lists()[5], "the owner's");
        std::thread::sleep(Duration::from_millis(5));
    }
    let looks = behind.looks();
    for _ in 0..20 {
        assert_eq!(lists(), all);
    }
    assert!(turns::was_quiet(&key, behind.now + 40));
    assert_eq!(behind.looks(), looks, "none is read again");
}

/// As while its plugin starts: the transcript changes no more after that.
#[test]
fn a_harness_that_could_not_be_asked_is_asked_again_and_one_that_answered_is_not() {
    let behind = Behind::new("turn-unasked", &["one"]);
    behind.says("one", "user", &prompt(&Behind::turn(1)), 10);
    behind.says("one", "assistant", "its", 20);
    let ends = behind.folder.join("ends");
    fs::write(&ends, "").unwrap();
    assert!(!behind.is_quiet("one", 20));
    assert!(behind.looks() > 0, "it was not asked");
    fs::remove_file(ends).unwrap();
    assert!(behind.is_quiet("one", 20));

    // That it can't be read is an answer.
    let before = behind.looks();
    fs::write(behind.file("one", "here"), "{}\n").unwrap();
    assert!(!behind.is_quiet("one", 20));
    let looks = behind.looks();
    assert!(looks > before, "it was not asked");
    assert!(!behind.is_quiet("one", 20));
    assert_eq!(behind.looks(), looks);
}

/// The log knows only the transcript it had before, which says nothing new.
#[test]
fn a_turn_in_another_transcript_than_the_log_read_is_told_by_that() {
    let mut behind = Behind::new("turn-two-files", &["one"]);
    behind.says("one", "user", &prompt(&Behind::turn(1)), 10);
    behind.says("one", "assistant", "its", 20);
    behind.is_read();
    assert!(turns::is_read(&Behind::key("one")) && behind.is_quiet("one", 20));

    // It goes on in one that begins with it, as after a move.
    fs::create_dir(behind.file("one", "there").parent().unwrap()).unwrap();
    fs::copy(behind.file("one", "here"), behind.file("one", "there")).unwrap();
    behind.records(&["one"], "there");
    behind.says_in("one", "there", "user", "words", 30);
    behind.says_in("one", "there", "assistant", "the owner's", 40);
    assert!(
        turns::is_quiet(&Behind::key("one"), behind.now + 40),
        "the log says so"
    );
    assert!(!is_listed_quiet(&Behind::key("one"), behind.now + 40));
    assert!(!behind.is_quiet("one", 40));

    // And in one of its own.
    behind.begins("one", "elsewhere");
    behind.records(&["one"], "elsewhere");
    behind.says_in("one", "elsewhere", "user", "words", 50);
    assert!(!behind.is_quiet("one", 50));
}

#[test]
fn a_rest_with_a_command_or_an_unreadable_record_is_no_groups_and_a_long_one_is_read() {
    let behind = Behind::new("turn-rest", &["long", "longer", "command", "unread"]);
    let long = "x".repeat(700 * 1024);
    for (no, name) in (1..).zip(["long", "longer", "command", "unread"]) {
        behind.says(name, "user", &prompt(&Behind::turn(no)), 10);
    }
    // Two parts and a bit, and more than is read for it.
    for (name, times) in [("long", 3), ("longer", 10)] {
        (0..times).for_each(|at| behind.says(name, "assistant", &long, 20 + at));
    }
    assert!(behind.is_quiet("long", 40));
    behind.says("long", "user", "words", 50);
    assert!(!behind.is_quiet("long", 60));
    assert!(!behind.is_quiet("longer", 40));

    behind.says("command", "assistant", "its", 20);
    assert!(behind.is_quiet("command", 20));
    // Taken in the middle of the turn, or a turn of its own: the log says, once it has it.
    let command = json!({"type": "command", "id": "typed", "text": "/model"});
    behind.writes("command", "here", &command.to_string());
    assert!(!behind.is_quiet("command", 30));
    behind.says("unread", "assistant", "its", 20);
    assert!(behind.is_quiet("unread", 20));
    behind.writes("unread", "here", r#"{"type": "unknown", "id": "what"}"#);
    assert!(!behind.is_quiet("unread", 30));
}

#[test]
fn a_prompt_that_its_harness_holds_is_not_what_runs() {
    let chat = Chat::new("turn-held");
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: conversation(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    let later = chrono::Utc::now().timestamp_millis() + 60_000;
    let quiet = |until| turns::is_quiet(&conversation(), until);
    let is_last = || turns::is_last(&conversation(), TURN).unwrap();
    chat.write(&[message("own", "words")]);
    chat.gives(TURN);
    // Its transcript may have it, and the log not yet.
    assert!(quiet(later) && !is_last());
    let mut typed = message("typed", "words");
    typed.content.at_ms = later;
    chat.write(&[typed]);
    assert!(quiet(later - 1) && !quiet(later));
    // It does not: what runs is the owner's, though that came before.
    let transcript = chat.desk.folder.path().join("transcript");
    std::fs::write(&transcript, "").unwrap();
    let stamp = stamp(&transcript).unwrap();
    ENDS.lock().unwrap().insert(key(), (transcript, stamp));
    assert!(!quiet(later - 1) && !is_last());
    let mut stored = message("stored", "words");
    stored.request = Some(TURN.into());
    stored.content.at_ms = later + 1;
    chat.write(&[stored]);
    assert!(quiet(later + 1) && is_last());
}

#[test]
fn what_runs_is_named_by_the_id_its_harness_has_it_under() {
    let chat = Chat::new("turn-named");
    let last = || turns::last(&conversation(), TURN).unwrap().unwrap().id;
    let given = |id: &str, text: &str, request: &str| {
        let mut row = message(id, text);
        row.request = Some(request.into());
        row
    };
    // One the log knows by its words alone.
    chat.write(&[message("one", &prompt(TURN))]);
    assert_eq!(last(), None);
    let [first, second] = ["1", "2"].map(|n| n.repeat(32));
    chat.write(&[given("again", &prompt(TURN), &first)]);
    assert_eq!(last(), Some(first));
    // Vendetta had it go on, and a command came into that.
    let on = format!("{} go on", Own::UsageLimit.line());
    let command = entry("in it", Kind::Message, "/model", json!({"command": true}));
    chat.write(&[given("goes on", &on, &second), command]);
    assert_eq!(last(), Some(second));
    chat.write(&[reply("its"), message("typed", "words")]);
    assert!(turns::last(&conversation(), TURN).unwrap().is_none());
}

#[test]
fn a_command_ends_no_turn_that_it_comes_into() {
    let chat = Chat::new("turn-command");
    let command = |id: &str| entry(id, Kind::Message, "/model", json!({"command": true}));
    let is_last = || turns::is_last(&conversation(), TURN).unwrap();
    chat.write(&[message("one", &prompt(TURN)), command("in it")]);
    assert!(is_last() && !came().next);
    chat.write(&[reply("its")]);
    assert_eq!(parts(&came()), ["its/0"]);
    // After it, one may be a turn of its own.
    chat.write(&[command("after it"), reply("not its")]);
    let over = came();
    assert_eq!((parts(&over), over.next), (vec!["its/0"], true));
    assert!(!is_last());
}

#[test]
fn the_last_reply_is_named_and_whether_its_links_are_checked() {
    let chat = Chat::new("turn-last");
    let links = "See [it](vendetta://file?path=a)";
    chat.write(&[
        message("one", &prompt(TURN)),
        reply("first"),
        entry("second", Kind::Reply, links, Value::Null),
    ]);
    let last = |have: &[&str]| {
        let came = found(have).unwrap().came;
        (came.last, came.links)
    };
    assert_eq!(last(&[]), (Some("second/0".into()), true));
    assert_eq!(last(&["second/0"]), last(&[]));
    chat.write(&[notice("back", "sent_back")]);
    assert_eq!(last(&[]), (Some("first/0".into()), false));
}

#[test]
fn a_stopped_turn_does_not_go_on_after_a_limit_and_the_owners_does() {
    let chat = Chat::new("turn-stopped-limit");
    let agents = [json!({"id": "a", "conversation_key": conversation()})];
    let was_stopped = || crate::agents::limit_resume::was_stopped(&agents, "a");
    chat.write(&[message("one", &prompt(TURN))]);
    group_members::update(|groups| {
        groups.join(Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: conversation(),
            process: "p".into(),
            stopped: None,
        })
    })
    .unwrap();
    assert!(!was_stopped());
    group_members::update(|groups| {
        groups.stopped("g", 1, TURN);
        Ok(())
    })
    .unwrap();
    assert!(was_stopped());
    chat.write(&[message("own", "words")]);
    assert!(!was_stopped());
}
