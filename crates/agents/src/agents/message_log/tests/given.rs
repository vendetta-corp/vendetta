//! Tests for messages given to an agent: which row each is, and what becomes of one with none.

use super::*;
use crate::agents::message_log::{Sending, give_up, given, inbox};
use crate::agents::prompts::Delivery;
use crate::agents::staged;
use std::sync::Mutex;
use vendetta_harness::native::StoredRow;
use vendetta_message_log::State;
use vendetta_protocol::InputBlockReason;

vendetta_instance::instance_local! {
    /// What the bridge says when it is asked; none while it does not answer.
    static TOLD: Mutex<Option<(Vec<StoredRow>, Vec<(String, Delivery)>)>> = const { Mutex::new(None) };
}

fn told(_: &Agent, _: &str) -> Option<Told> {
    let (rows, fates) = TOLD.lock().unwrap().clone()?;
    Some(Told {
        fates,
        rows,
        dialog_ends: Vec::new(),
    })
}

fn tell(rows: &[(&str, &str, u32)], dropped: &[&str]) {
    let rows = rows.iter().map(|(id, row, part)| StoredRow {
        id: (*id).into(),
        row: (*row).into(),
        part: *part,
    });
    let dropped = dropped.iter().map(|id| ((*id).into(), Delivery::Dropped));
    *TOLD.lock().unwrap() = Some((rows.collect(), dropped.collect()));
}

/// The bridge says of these alone that they were taken back.
fn tell_taken_back(ids: &[String]) {
    let fates = ids.iter().map(|id| (id.clone(), Delivery::Cancelled));
    *TOLD.lock().unwrap() = Some((Vec::new(), fates.collect()));
}

/// A session's agent that runs as long as the test, or has ended.
fn agent(runs: bool) -> (Agent, String) {
    let (pid, start) = if runs {
        let pid = std::process::id();
        (pid, crate::agents::discovery::process_start(pid))
    } else {
        (u32::MAX, "99".into())
    };
    let agent = crate::agents::prompts::session_agent("claude", pid, SESSION).unwrap();
    (agent, start)
}

impl Desk {
    fn giving(&self) -> Keeper {
        let mut keeper = self.keeper();
        keeper.asks = told;
        given::open(true);
        inbox::opened(&keeper.log);
        keeper
    }

    /// A record of a prompt, with the Mod's mark or as someone typed it.
    fn prompt(&self, id: &str, text: &str, marked: bool) -> Value {
        let mut record = self.record(id, "user", "", json!(text));
        record["timestamp"] = json!(chrono::Utc::now().to_rfc3339());
        record["origin"] = match marked {
            true => json!({"kind": "plugin", "name": "vendetta", "asUser": true}),
            false => json!({"kind": "composer"}),
        };
        record
    }
}

/// Gives the agent `text` in a send of its own, and has the keeper write it: its id.
fn give(keeper: &mut Keeper, agent: &(Agent, String), text: &str) -> String {
    give_in(&mut Sending::default(), keeper, agent, text)
}

fn give_in(
    send: &mut Sending,
    keeper: &mut Keeper,
    (agent, start): &(Agent, String),
    text: &str,
) -> String {
    let id = send.give(agent, start, text).unwrap().unwrap();
    keeper.take_given().unwrap();
    id
}

/// A message: its row and part, its id, and its state.
type Seen = (Option<(String, i64)>, Option<String>, State);

fn messages(keeper: &Keeper) -> Vec<Seen> {
    let page = keeper
        .log()
        .page(&keeper.chats[&key()].id, None, 1000)
        .unwrap();
    let rows = page.rows.into_iter().chain(page.waiting);
    rows.filter(|row| row.kind == Kind::Message)
        .map(|row| {
            let source = row.source.map(|source| (source.id, source.part));
            (source, row.request, row.state.unwrap())
        })
        .collect()
}

fn read(row: &str, part: i64, id: &str) -> Seen {
    (Some((row.into(), part)), Some(id.into()), State::Read)
}

#[test]
fn a_message_is_the_row_its_bridge_names_once_the_transcript_has_it() {
    let desk = Desk::new("log-given");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.giving();
    let agent = agent(true);
    let one = give(&mut keeper, &agent, "same words");
    assert_eq!(messages(&keeper), [(None, Some(one.clone()), State::Given)]);
    // Named, and not in the transcript yet.
    tell(&[(&one, "row", 0)], &[]);
    desk.read(&mut keeper);
    keeper.follow_given().unwrap();
    assert_eq!(messages(&keeper).last().unwrap().2, State::Given);
    desk.write(&[
        desk.prompt("typed", "same words", false),
        desk.prompt("row", "same words", true),
    ]);
    desk.read(&mut keeper);
    let all = messages(&keeper);
    assert_eq!(all[1].0, Some(("typed".into(), 0)));
    assert_eq!(all[1].1, None);
    assert_eq!(all[2], read("row", 0, &one));
    assert!(keeper.given.is_empty());
}

#[test]
fn a_bridge_without_a_mod_gets_a_message_under_its_id_and_names_its_row() {
    use crate::agents::interactive::{self, tests::Fixture};
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-given-bridge");
    // Short enough for a socket's name.
    let state = vendetta_layers_testing::tempdir().unwrap();
    desk.instance.set_var("XDG_STATE_HOME", state.path());
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (_, start) = agent(true);
    let pid = std::process::id();
    let agent = crate::agents::prompts::session_agent("fixture", pid, SESSION).unwrap();
    let bridge = Fixture::at(state, interactive::directory().unwrap(), &agent);
    let mut ready = bridge.response(None, None);
    ready["text_supported"] = json!(true);
    // One that runs on from before would refuse a message with an id.
    let served = bridge.serve(vec![ready.clone(), bridge.response(None, Some(true))]);
    let mut send = Sending::default();
    interactive::send_text(&agent, &start, "words", false, None, &mut send).unwrap();
    assert_eq!(served.join().unwrap()[1].get("request"), None);
    assert!(send.row().is_none());
    ready["takes_ids"] = json!(true);
    let served = bridge.serve(vec![ready.clone(), bridge.response(None, Some(true))]);
    let mut send = Sending::default();
    interactive::send_text(&agent, &start, "words", false, None, &mut send).unwrap();
    let asked = served.join().unwrap();
    let id = asked[1]["request"].as_str().unwrap().to_owned();
    assert_eq!(asked[1]["op"], "text");
    assert_eq!(send.row().unwrap().source, given::message_of(&id));
    keeper.take_given().unwrap();
    assert_eq!(keeper.given.values().next().unwrap().open[0].name, id);
    ready["rows"] = json!([{"id": id, "row": "entry", "part": 0}]);
    let served = bridge.serve(vec![ready]);
    let told = interactive::told(&agent, &start).unwrap();
    served.join().unwrap();
    assert_eq!(
        (&told.rows[0].id, told.rows[0].row.as_str()),
        (&id, "entry")
    );
}

#[test]
fn messages_given_as_one_and_joined_to_a_result_each_have_their_own_place() {
    let desk = Desk::new("log-given-several");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let ids: Vec<String> = ["one", "two", "three"]
        .iter()
        .map(|text| give(&mut keeper, &agent, text))
        .collect();
    tell(
        &[
            (&ids[0], "row", 0),
            (&ids[1], "row", 1),
            (&ids[2], "result", 1),
        ],
        &[],
    );
    let steer = |text: &str| json!({"type": "text", "text": format!("The user sent a new message while you were working:\n{text}")});
    let result = json!({"type": "tool_result", "tool_use_id": "tool", "content": "ok"});
    desk.write(&[
        desk.prompt("row", "one\n\ntwo", true),
        desk.record(
            "result",
            "user",
            "",
            json!([result, steer("typed there"), steer("three")]),
        ),
    ]);
    desk.read(&mut keeper);
    let all = messages(&keeper);
    assert_eq!(all.len(), 4);
    assert_eq!(all[0], read("row", 0, &ids[0]));
    assert_eq!(all[1], read("row", 1, &ids[1]));
    assert_eq!((&all[2].0, &all[2].1), (&Some(("result".into(), 0)), &None));
    assert_eq!(all[3], read("result", 1, &ids[2]));
    // The apps draw the first two as one: no difference.
    let chat = &keeper.chats[&key()].id;
    assert_eq!(
        check::compare(&keeper.log(), chat, &desk.apps()).unwrap(),
        None
    );
}

#[test]
fn after_a_crash_the_marked_row_with_its_words_is_the_message_or_it_may_have_arrived() {
    let desk = Desk::new("log-given-crash");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let ended = agent(false);
    let [lost, found] = ["lost", "found"].map(|text| give(&mut keeper, &ended, text));
    // Its bridge named a row the crash kept from the disk, and never the other.
    keeper.asks = told;
    tell(&[(&lost, "unwritten", 0)], &[]);
    drop(keeper);
    desk.write(&[
        desk.prompt("typed", "found", false),
        desk.prompt("another's", "other words", true),
        desk.prompt("row", "found", true),
    ]);
    // The next worker knows them from the log.
    let mut keeper = desk.giving();
    keeper.targets = desk.targets_of(false);
    desk.read(&mut keeper);
    keeper.follow_given().unwrap();
    let all = messages(&keeper);
    assert_eq!(all[..2].iter().filter(|row| row.1.is_some()).count(), 0);
    assert_eq!(all[2], read("row", 0, &found));
    assert_eq!(all[3], (None, Some(lost), State::MayHaveArrived));
    assert!(keeper.given.is_empty());
    keeper.follow_given().unwrap();
    assert_eq!(messages(&keeper), all);
}

#[test]
fn a_row_waits_for_its_bridges_word_while_the_agent_runs() {
    let desk = Desk::new("log-given-waits");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let id = give(&mut keeper, &agent(true), "words");
    desk.write(&[desk.prompt("typed", "words", false)]);
    desk.read(&mut keeper);
    assert_eq!(messages(&keeper), [(None, Some(id.clone()), State::Given)]);
    // Typed there, it turns out: the message is another row.
    desk.write(&[desk.prompt("row", "words", true)]);
    tell(&[(&id, "row", 0)], &[]);
    desk.read(&mut keeper);
    // Its own words told both apart, so none waits any more.
    assert_eq!(messages(&keeper)[1], read("row", 0, &id));
}

#[test]
fn a_message_refused_or_dropped_says_so_and_one_passed_by_waits_for_its_own_row() {
    let desk = Desk::new("log-given-refused");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let mut send = Sending::default();
    let refused = give_in(&mut send, &mut keeper, &agent, "a");
    let [dropped, passed, last] = ["b", "c", "d"].map(|text| give(&mut keeper, &agent, text));
    // Dropped, it is still this send's to give again.
    tell(&[], &[&refused]);
    keeper.follow_given().unwrap();
    assert_eq!(keeper.given[&key()].open.len(), 4);
    send.refused();
    // Another way it is the same message, which the first attempt's fate is not of.
    let again = give_in(&mut send, &mut keeper, &agent, "a");
    keeper.follow_given().unwrap();
    assert_ne!(again, refused);
    assert_eq!(keeper.given[&key()].open.len(), 4);
    assert_eq!(keeper.given[&key()].open[3].request, refused);
    send.refused();
    drop(send);
    keeper.take_given().unwrap();
    tell(&[(&last, "row", 0)], &[&dropped]);
    keeper.follow_given().unwrap();
    desk.write(&[desk.prompt("row", "d", true)]);
    desk.read(&mut keeper);
    let state = |keeper: &Keeper, id: &String| {
        let all = messages(keeper);
        all.iter().find(|row| row.1.as_ref() == Some(id)).unwrap().2
    };
    assert_eq!(state(&keeper, &refused), State::Refused);
    assert_eq!(state(&keeper, &dropped), State::Refused);
    assert_eq!(state(&keeper, &passed), State::Given);
    assert_eq!(state(&keeper, &last), State::Read);
    // Its harness had it in a queue of its own, and stores it after a later one.
    tell(&[(&passed, "queued", 0)], &[]);
    desk.write(&[desk.prompt("queued", "c", true)]);
    desk.read(&mut keeper);
    assert_eq!(state(&keeper, &passed), State::Read);
    assert_eq!(messages(&keeper).len(), 4, "each is there once");
    assert!(keeper.given.is_empty());
}

/// Twenty tries of a message while its agent can't take it, each a send of its own.
#[test]
fn a_message_tried_again_and_again_is_one_row() {
    let desk = Desk::new("log-given-tries");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let sending = || Sending::of(Some("held-1".into()));
    let refuse = |keeper: &mut Keeper| {
        let mut send = sending();
        let id = give_in(&mut send, keeper, &agent, "words");
        send.refused();
        send.waits();
        drop(send);
        // Its Mod took it back, and says so before the log hears that it waits.
        tell(&[], &[&id]);
        keeper.follow_given().unwrap();
        id
    };
    let mut tries: Vec<String> = Vec::new();
    for turn in 0..20 {
        if turn == 10 {
            // The worker after this one goes on where it was.
            drop(keeper);
            keeper = desk.giving();
        }
        tries.push(refuse(&mut keeper));
        keeper.take_given().unwrap();
        let all = messages(&keeper);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].2, State::Waiting);
    }
    // Its sender can name the row before any of them, and is told it as it is given.
    let mut send = sending();
    assert!(send.row().is_none());
    give_in(&mut send, &mut keeper, &agent, "words");
    let row = send.row().unwrap();
    assert_eq!(row.source, vendetta_protocol::given_source("held-1"));
    assert_eq!(messages(&keeper)[0].1.as_ref(), Some(&row.source));
    send.refused();
    send.waits();
    drop(send);
    tries.dedup();
    assert_eq!(tries.len(), 20, "each attempt has a fate of its own");
    // Typed there by the owner meanwhile: no try of ours.
    desk.write(&[desk.prompt("typed", "words", true)]);
    desk.read(&mut keeper);
    assert_eq!(messages(&keeper).len(), 2);
    let last = give_in(&mut sending(), &mut keeper, &agent, "words");
    tell(&[(&last, "row", 0)], &[]);
    desk.write(&[desk.prompt("row", "words", true)]);
    desk.read(&mut keeper);
    let all = messages(&keeper);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[1], read("row", 0, all[1].1.as_ref().unwrap()));
    assert!(keeper.given.is_empty());
}

/// The next try goes before the log hears that the last one waits.
#[test]
fn a_late_word_of_the_last_try_leaves_the_new_one_given() {
    let desk = Desk::new("log-given-late");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let mut first = Sending::of(Some("held-1".into()));
    first.give(&agent, &start, "words").unwrap().unwrap();
    first.refused();
    first.waits();
    let mut next = Sending::of(Some("held-1".into()));
    next.give(&agent, &start, "words").unwrap().unwrap();
    drop(first);
    keeper.take_given().unwrap();
    assert_eq!(messages(&keeper).len(), 1);
    assert_eq!(messages(&keeper)[0].2, State::Given);
}

/// A worker that just started: a photo or first message waits for the log to open.
#[test]
fn a_message_past_the_inbox_waits_for_the_log_to_open() {
    let desk = Desk::new("log-given-early");
    let _entered = desk.instance.enter();
    let agent = agent(true);
    // Where no log is kept, nothing waits for one.
    let mut send = Sending::of(Some("early".into()));
    assert!(send.give(&agent.0, &agent.1, "words").unwrap().is_none());
    inbox::expected();
    let mut keeper = None;
    let given = std::thread::scope(|scope| {
        let given =
            vendetta_instance::scoped(scope, || send.give(&agent.0, &agent.1, "words").unwrap());
        // Opened after it is asked for, or before: it is noted either way.
        keeper = Some(desk.giving());
        given.join().unwrap()
    });
    let keeper = keeper.as_mut().unwrap();
    keeper.take_given().unwrap();
    assert_eq!(messages(keeper).len(), 1);
    assert!(given.is_some());
}

/// Its folder can't be opened, as with wrong permissions or a failing disk: that it can't be told
/// what the log holds ends, however often it is tried, and nothing waits for it any more.
#[test]
fn a_log_that_never_opens_is_waited_for_only_so_long() {
    let desk = Desk::new("log-given-never");
    let _entered = desk.instance.enter();
    let agent = agent(true);
    let limit = Duration::from_millis(300);
    let limits = [("GIVEN_UP", limit), ("OPEN", Duration::from_secs(60))];
    for (name, limit) in limits {
        let name = format!("VENDETTA_TEST_MESSAGE_LOG_{name}_MS");
        desk.instance.set_var(&name, limit.as_millis().to_string());
    }
    fs::create_dir_all(directory().parent().unwrap()).unwrap();
    fs::write(directory(), "no folder").unwrap();
    let room = Room {
        accept: 0,
        delete: 0,
    };
    inbox::expected();
    let started = Instant::now();
    assert!(inbox::hidden());
    while inbox::hidden() {
        assert!(started.elapsed() < Duration::from_secs(20));
        inbox::closed(&Log::open(&directory(), room).err().unwrap());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(started.elapsed() >= limit);
    // Nothing is saved there: words go as photos do.
    assert!(inbox::never_opens() && !inbox::saves(crate::agents::harness::capabilities("claude")));
    // It would wait a minute for a log that may still open.
    let mut send = Sending::of(Some("photo".into()));
    assert!(send.give(&agent.0, &agent.1, "words").unwrap().is_none());
    assert!(started.elapsed() < Duration::from_secs(30));
    // Open after all, it is as any other, also when it closes again.
    fs::remove_file(directory()).unwrap();
    drop(desk.giving());
    assert!(inbox::hidden());
    inbox::closed(&Error::InUse);
    assert!(inbox::hidden());
}

/// A new agent's first message is tried once; one the harness may have got is not refused by that.
#[test]
fn a_message_given_up_is_refused_when_it_waits_and_only_then() {
    let desk = Desk::new("log-given-up");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let mut send = Sending::of(Some("first".into()));
    give_in(&mut send, &mut keeper, &agent, "words");
    send.refused();
    send.waits();
    drop(send);
    let mut sent = Sending::of(Some("gone".into()));
    give_in(&mut sent, &mut keeper, &agent, "others");
    drop(sent);
    keeper.take_given().unwrap();
    let states = |keeper: &Keeper| messages(keeper).iter().map(|row| row.2).collect::<Vec<_>>();
    assert_eq!(states(&keeper), [State::Waiting, State::Given]);
    give_up("first");
    give_up("gone");
    keeper.take_given().unwrap();
    assert_eq!(states(&keeper), [State::Refused, State::Given]);
}

#[test]
fn a_message_that_waits_as_its_agent_ends_never_arrived_and_a_refused_one_ends_at_once() {
    let desk = Desk::new("log-given-waited");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(false);
    for (request, waits, state) in [("a", true, State::Waiting), ("b", false, State::Refused)] {
        let mut send = Sending::of(Some(request.into()));
        give_in(&mut send, &mut keeper, &agent, request);
        send.refused();
        if waits {
            send.waits();
        }
        drop(send);
        keeper.take_given().unwrap();
        let all = messages(&keeper);
        assert!(all.iter().any(|row| row.2 == state), "{request}: {all:?}");
    }
    desk.read(&mut keeper);
    keeper.targets = desk.targets_of(false);
    keeper.follow_given().unwrap();
    let all = messages(&keeper);
    assert!(all.iter().all(|row| row.2 == State::Refused), "{all:?}");
}

#[test]
fn the_same_words_sent_again_are_another_message() {
    let desk = Desk::new("log-given-same-words");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let mut send = Sending::default();
    let first = give_in(&mut send, &mut keeper, &agent, "ok");
    send.refused();
    drop(send);
    let second = give(&mut keeper, &agent, "ok");
    let all = messages(&keeper);
    assert_eq!(all.len(), 2);
    assert!(all.contains(&(None, Some(first), State::Refused)));
    assert!(all.contains(&(None, Some(second), State::Given)));
}

#[test]
fn the_worker_after_asks_for_the_last_attempt_and_not_the_first() {
    let desk = Desk::new("log-given-attempts");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    let mut send = Sending::default();
    let first = give_in(&mut send, &mut keeper, &agent, "go on");
    let mut last = first.clone();
    for _ in 0..2 {
        send.refused();
        let next = give_in(&mut send, &mut keeper, &agent, "go on");
        assert_ne!(next, last);
        last = next;
    }
    drop(send);
    drop(keeper);
    let mut keeper = desk.giving();
    let messages_of = |keeper: &mut Keeper, dropped: &str| {
        tell(&[], &[dropped]);
        let start = agent.1.clone();
        keeper.given.get_mut(&key()).unwrap().open[0].to = Some((agent.0.clone(), start));
        keeper.follow_given().unwrap();
        messages(keeper)
    };
    // Its harness still tells what became of the first.
    let given = [(None, Some(first.clone()), State::Given)];
    assert_eq!(messages_of(&mut keeper, &first), given);
    let refused = [(None, Some(first), State::Refused)];
    assert_eq!(messages_of(&mut keeper, &last), refused);
}

#[test]
fn a_joined_message_whose_agent_ended_untold_is_the_marked_part() {
    let desk = Desk::new("log-given-joined-crash");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    *TOLD.lock().unwrap() = None;
    let id = give(&mut keeper, &agent(false), "<b>words");
    let steer = |text: &str| json!({"type": "text", "text": format!("The user sent a new message while you were working:\n{text}")});
    let result = json!({"type": "tool_result", "tool_use_id": "tool", "content": "ok"});
    let blocks = [result, steer("words"), steer("<b>words\n"), steer("<tag>")];
    let mut record = desk.record("result", "user", "", json!(blocks));
    record["timestamp"] = json!(chrono::Utc::now().to_rfc3339());
    desk.write(&[record]);
    desk.read(&mut keeper);
    let all = messages(&keeper);
    assert_eq!(all.len(), 3, "{all:?}");
    assert_eq!((&all[0].0, &all[0].1), (&Some(("result".into(), 0)), &None));
    assert_eq!(all[1], read("result", 1, &id));
    // The tagged one, which history leaves out.
    assert_eq!((&all[2].0, &all[2].1), (&Some(("result".into(), 2)), &None));
}

#[test]
fn no_log_takes_no_message_and_a_command_is_none() {
    let desk = Desk::new("log-given-none");
    let _entered = desk.instance.enter();
    let (agent, start) = agent(true);
    let give = |text| Sending::default().give(&agent, &start, text).unwrap();
    assert_eq!(give("words"), None);
    let _keeper = desk.giving();
    assert_eq!(give("/compact"), None);
}

#[test]
fn a_new_conversation_is_looked_for_and_its_rows_stay_known_until_it_is_read() {
    for runs in [true, false] {
        let desk = Desk::new("log-given-new");
        let _entered = desk.instance.enter();
        let mut keeper = desk.giving();
        keeper.targets.clear();
        let id = give(&mut keeper, &agent(runs), "words");
        // Looked for before the harness wrote it.
        desk.read(&mut keeper);
        tell(&[(&id, "row", 0)], &[]);
        keeper.next_list = Instant::now() + Duration::from_secs(60);
        keeper.follow_given().unwrap();
        assert_eq!(messages(&keeper)[0].2, State::Given, "{runs}");
        assert!(keeper.next_list <= Instant::now(), "{runs}");
        // The bridge names newer ones alone by now, and it is no row of ours by its mark.
        tell(&[("other", "newer", 0)], &[]);
        desk.write(&[desk.prompt("row", "words", false)]);
        keeper.targets = desk.targets_of(runs);
        desk.read(&mut keeper);
        assert_eq!(messages(&keeper), [read("row", 0, &id)], "{runs}");
    }
}

#[test]
fn a_message_given_for_somebody_else_names_them_and_the_owner_s_nobody() {
    use crate::agents::prompts::{Origin, OriginKind};
    let desk = Desk::new("log-given-senders");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let agent = agent(true);
    for origin in [
        Origin::owner(),
        Origin::of(OriginKind::Schedule, Some("daily".into())),
    ] {
        let mut send = Sending::default();
        send.from(&origin);
        give_in(&mut send, &mut keeper, &agent, "words");
    }
    let page = keeper
        .log()
        .page(&keeper.chats[&key()].id, None, 0)
        .unwrap();
    let senders: Vec<_> = page
        .waiting
        .iter()
        .map(|row| row.sender.as_deref())
        .collect();
    assert_eq!(senders, [None, Some("schedule")]);
}

#[test]
fn a_message_given_twice_in_one_send_counts_as_its_last_try() {
    let desk = Desk::new("log-given-last-try");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (mut agent, start) = agent(true);
    let mut send = Sending::default();
    let first = send.give(&agent, &start, "words").unwrap().unwrap();
    keeper.take_given().unwrap();
    send.refused();
    let second = send.give(&agent, &start, "words").unwrap().unwrap();
    // On the disk before it goes, whatever this thread does meanwhile.
    let row = keeper.log().sent(&first).unwrap().unwrap();
    assert_eq!(given::attempt_of(row.data.as_deref()), Some(second.clone()));
    // Said of the first try only, as this thread has yet to hear of the second.
    tell(&[], &[&first]);
    send.refused();
    let session = std::mem::take(&mut agent.session_id);
    assert_eq!(send.give(&agent, &start, "words").unwrap(), None);
    agent.session_id = session;
    drop(send);
    keeper.ask(&key()).unwrap();
    assert_eq!(messages(&keeper), [(None, Some(first), State::Given)]);
}

pub(super) fn kept(command: bool) -> inbox::Kept {
    inbox::Kept {
        origin: crate::agents::prompts::Origin::owner(),
        owners: true,
        command,
        schedule: None,
        naming: None,
        to: None,
        given_ms: None,
        starts_by: None,
        starts: None,
        about: Vec::new(),
        cancelled: false,
        files: Vec::new(),
        recordings: Vec::new(),
        after_turn: None,
        group: None,
    }
}

fn state(request: &str) -> (State, Option<String>) {
    let message = inbox::find(request).unwrap().unwrap();
    (message.state, message.why)
}

#[test]
fn a_message_of_the_inbox_waits_goes_back_and_is_read_under_its_request() {
    let desk = Desk::new("log-inbox");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let taken = inbox::accept(&session_key(&agent), "device-1", "words", &kept(false)).unwrap();
    assert_eq!(taken.state, State::Waiting);
    assert!(taken.conversation_key().ends_with(SESSION));
    // The same again is the same, whatever it says.
    let again = inbox::accept(&session_key(&agent), "device-1", "other", &kept(false)).unwrap();
    assert_eq!((again.key, &*again.text), (taken.key, "words"));
    assert!(taken.wait(InputBlockReason::Busy).unwrap());
    assert_eq!(state("device-1"), (State::Waiting, Some("busy".into())));
    let edited = inbox::edit("device-1", "better words").unwrap().unwrap();
    // Refused by the harness, it waits again and goes under another id.
    let mut send = Sending::kept(edited, false);
    let first = send.give(&agent, &start, "").unwrap().unwrap();
    send.refused();
    drop(send);
    let given = inbox::find("device-1").unwrap().unwrap();
    assert!(given.its_process_runs());
    assert!(given.wait(InputBlockReason::Stopped).unwrap());
    keeper.take_given().unwrap();
    assert!(keeper.given.is_empty());
    let mut send = Sending::kept(inbox::find("device-1").unwrap().unwrap(), false);
    let second = send.give(&agent, &start, "").unwrap().unwrap();
    assert_ne!(first, second);
    drop(send);
    assert!(inbox::edit("device-1", "too late").unwrap().is_none());
    // Asked once more, as after a crash, it goes under the id it had.
    let mut send = Sending::kept(inbox::find("device-1").unwrap().unwrap(), true);
    assert_eq!(send.give(&agent, &start, "").unwrap(), Some(second.clone()));
    drop(send);
    // What was read before is no word on what is now.
    assert!(!given.settle(State::Refused, None).unwrap());
    // The next worker knows where it was.
    drop(keeper);
    let mut keeper = desk.giving();
    let open: Vec<String> = inbox::unsettled()
        .unwrap()
        .into_iter()
        .map(|message| message.request)
        .collect();
    assert_eq!(open, ["device-1"]);
    tell(&[(&given::message_of(&second), "row", 0)], &[]);
    desk.write(&[desk.prompt("row", "better words", true)]);
    desk.read(&mut keeper);
    assert_eq!(messages(&keeper), [read("row", 0, "device-1")]);
    assert_eq!(state("device-1").0, State::Read);
    assert!(inbox::unsettled().unwrap().is_empty());
}

/// The queue of a chat as its readers get it, where that is all there is: each message's request,
/// state, and whether it stands.
fn queue(keeper: &Keeper) -> Vec<(String, String, bool)> {
    let (chat, queue) = queue_in(keeper);
    assert!(chat["said"].is_null(), "shown in the chat: {chat}");
    assert_eq!(chat["queue_only"], true);
    queue
}

/// The chat, and its queue.
fn queue_in(keeper: &Keeper) -> (Value, Vec<(String, String, bool)>) {
    let log = keeper.log();
    let source = super::super::reading::Source::Own(&log);
    let listed = super::super::reading::answer(&source, "chat_log_chats", json!({})).unwrap();
    let chat = listed["chats"][0].clone();
    let queue = chat["queue"].as_array().cloned().unwrap_or_default();
    let shown = |row: Value| {
        let text = |name: &str| row[name].as_str().unwrap().to_owned();
        (text("prompt"), text("state"), row["paused"] == true)
    };
    (chat, queue.into_iter().map(shown).collect())
}

#[test]
fn a_queue_keeps_its_order_over_restarts_and_what_was_being_handed_on_is_not_given_again() {
    let desk = Desk::new("log-queue");
    let _entered = desk.instance.enter();
    let keeper = desk.giving();
    let (agent, _) = agent(true);
    let key = session_key(&agent);
    let queued = inbox::Kept {
        after_turn: Some(inbox::AfterTurn::default()),
        ..kept(false)
    };
    for request in ["one", "two", "three"] {
        inbox::accept(&key, request, request, &queued).unwrap();
    }
    let find = |request: &str| inbox::find(request).unwrap().unwrap();
    find("three").move_to(0).unwrap();
    let row = |request: &str, state: &str, paused| (request.to_owned(), state.to_owned(), paused);
    let waits = |requests: [&str; 3]| requests.map(|request| row(request, "waiting", false));
    assert_eq!(queue(&keeper), waits(["three", "one", "two"]));
    drop(keeper);
    let keeper = desk.giving();
    assert_eq!(queue(&keeper), waits(["three", "one", "two"]));
    // Stopped, none goes.
    inbox::pause(&key, true).unwrap();
    assert!(!find("three").hands_on().unwrap());
    inbox::pause(&key, false).unwrap();
    assert!(find("three").hands_on().unwrap());
    assert!(!find("three").hands_on().unwrap(), "handed on once");
    drop(keeper);
    let keeper = desk.giving();
    let after = [
        row("three", "may_have_arrived", false),
        row("one", "waiting", true),
        row("two", "waiting", true),
    ];
    assert_eq!(queue(&keeper), after);
    // Its owner sends it again: one message, in its place, and the queue goes on.
    find("three").send_again().unwrap();
    assert_eq!(queue(&keeper), waits(["three-again", "one", "two"]));
    // Taken, it is gone for good, and known by its request.
    assert!(find("three-again").leaves_queue().unwrap());
    assert!(inbox::find("three-again").unwrap().is_none());
    assert!(inbox::is_over("three-again").unwrap());
    let left = keeper.log().sent("three-again").unwrap().unwrap();
    assert_eq!((left.text.as_str(), left.data), ("", None));
}

/// One that was being handed on as its worker ended may have arrived: nothing gives it again.
#[test]
fn a_groups_turn_that_was_being_handed_on_is_not_given_again_and_stops_no_queue() {
    let desk = Desk::new("log-group-handed-on");
    let _entered = desk.instance.enter();
    let keeper = desk.giving();
    let key = session_key(&agent(true).0);
    let queued = inbox::Kept {
        after_turn: Some(inbox::AfterTurn::default()),
        ..kept(false)
    };
    let group = inbox::Kept {
        group: Some(inbox::GroupTurn {
            group: "g".into(),
            no: 1,
        }),
        ..kept(false)
    };
    inbox::accept(&key, "queued", "words", &queued).unwrap();
    let turn = inbox::accept(&key, "turn", "words", &group).unwrap();
    inbox::accept(&key, "waits", "words", &group).unwrap();
    assert!(turn.hands_on().unwrap());
    drop(keeper);
    let _keeper = desk.giving();
    assert_eq!(state("turn").0, State::MayHaveArrived);
    assert_eq!(state("waits").0, State::Waiting);
    let queue = inbox::queue(&key).unwrap();
    assert_eq!(queue.len(), 1);
    assert!(!queue[0].kept.after_turn.as_ref().unwrap().paused);
}

#[test]
fn a_queue_that_stands_goes_on_by_its_owner_alone() {
    let desk = Desk::new("log-queue-stands");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, _) = agent(true);
    let key = session_key(&agent);
    let queued = inbox::Kept {
        after_turn: Some(inbox::AfterTurn::default()),
        ..kept(false)
    };
    let add = |request: &str| inbox::accept(&key, request, request, &queued).unwrap();
    let find = |request: &str| inbox::find(request).unwrap().unwrap();
    let row = |request: &str, state: &str, paused| (request.to_owned(), state.to_owned(), paused);
    add("lost");
    assert!(find("lost").hands_on().unwrap());
    drop(keeper);
    keeper = desk.giving();
    // Nobody can say whether that arrived: what comes behind it stands too.
    for request in ["one", "two", "three"] {
        add(request);
    }
    let lost = row("lost", "may_have_arrived", false);
    let stands = |requests: [&str; 3]| requests.map(|request| row(request, "waiting", true));
    let [one, two, three] = stands(["one", "two", "three"]);
    let all = [lost.clone(), one.clone(), two.clone(), three.clone()];
    assert_eq!(queue(&keeper), all);
    // It has no place to be moved to, and moving another starts nothing.
    assert!(find("lost").move_to(2).is_err());
    assert_eq!(queue(&keeper), all);
    find("three").move_to(1).unwrap();
    assert_eq!(queue(&keeper), [lost, three, one, two]);

    // Sent again it takes its own place, whatever came since, and once: also when that has gone.
    let lost = find("lost");
    lost.send_again().unwrap();
    let goes = |requests: &[&str]| -> Vec<_> {
        let goes = requests
            .iter()
            .map(|request| row(request, "waiting", false));
        goes.collect()
    };
    assert_eq!(queue(&keeper), goes(&["lost-again", "three", "one", "two"]));
    assert!(find("lost-again").leaves_queue().unwrap());
    lost.send_again().unwrap();
    assert_eq!(queue(&keeper), goes(&["three", "one", "two"]));

    // Paused once it was read to be given, it is not.
    let read = find("three");
    super::super::noted().given = false;
    read.pause_queue(true).unwrap();
    assert!(super::super::noted().given, "the keeper tells of it");
    assert!(inbox::give(&read, (7, "start"), "first").is_err());
    assert_eq!(queue(&keeper), stands(["three", "one", "two"]));
    read.pause_queue(false).unwrap();
    // Given back at once it waits in the queue as before, with nothing between.
    let read = find("three");
    inbox::give(&read, (7, "start"), "first").unwrap();
    assert_eq!(queue_in(&keeper).1, goes(&["one", "two"]));
    find("three")
        .is_queued_again(read.kept.after_turn.as_ref().unwrap())
        .unwrap();
    drop(keeper);
    let keeper = desk.giving();
    assert_eq!(queue(&keeper), goes(&["three", "one", "two"]));
    // One on its way has no place among those shown.
    assert!(find("three").hands_on().unwrap());
    find("two").move_to(0).unwrap();
    let mut left = queue(&keeper);
    assert_eq!(left.remove(0), row("three", "given", false));
    assert_eq!(left, goes(&["two", "one"]));
}

#[test]
fn a_saved_message_names_its_sender_while_it_waits_and_once_it_was_read_after_a_restart() {
    use crate::agents::prompts::{Origin, OriginKind};
    let desk = Desk::new("log-inbox-sender");
    let _entered = desk.instance.enter();
    let keeper = desk.giving();
    let (agent, start) = agent(true);
    let by = |origin: Origin| inbox::Kept {
        origin,
        ..kept(false)
    };
    let tester = Origin::of(OriginKind::Agent, Some("Tester".into()));
    inbox::accept(&session_key(&agent), "theirs", "their words", &by(tester)).unwrap();
    inbox::accept(
        &session_key(&agent),
        "own",
        "own words",
        &by(Origin::owner()),
    )
    .unwrap();
    let named = |keeper: &Keeper| {
        ["theirs", "own"].map(|request| {
            let row = keeper.log().sent(request).unwrap().unwrap();
            let data: Value = serde_json::from_str(row.data.as_deref().unwrap()).unwrap();
            let name = data["origin"]["name"].as_str().map(str::to_owned);
            (row.sender, name)
        })
    };
    let expected = [
        (Some("agent".to_owned()), Some("Tester".to_owned())),
        (None, None),
    ];
    assert_eq!(named(&keeper), expected);
    drop(keeper);
    let mut keeper = desk.giving();
    assert_eq!(named(&keeper), expected);
    let mut ids = Vec::new();
    for request in ["theirs", "own"] {
        let message = inbox::find(request).unwrap().unwrap();
        let mut send = Sending::kept(message, false);
        ids.push(send.give(&agent, &start, "").unwrap().unwrap());
    }
    // Restarted once more, with both on their way: what the worker remembered of them is gone.
    drop(keeper);
    keeper = desk.giving();
    tell(&[(&ids[0], "row1", 0), (&ids[1], "row2", 0)], &[]);
    desk.write(&[
        desk.prompt("row1", "their words", true),
        desk.prompt("row2", "own words", true),
    ]);
    desk.read(&mut keeper);
    assert_eq!(state("theirs").0, State::Read);
    assert_eq!(state("own").0, State::Read);
    assert_eq!(named(&keeper), expected);
}

/// A worker from before the inbox marks what waits as given when it starts, and gives none of it. One
/// sent to it again under its request it gives in a row of its own.
#[test]
fn what_an_older_worker_only_marked_as_given_still_waits() {
    let desk = Desk::new("log-given-older");
    let _entered = desk.instance.enter();
    let keeper = desk.giving();
    let (agent, start) = agent(true);
    let requests = ["first", "behind", "went", "refused"];
    let taken = requests.map(|request| {
        let taken = inbox::accept(&session_key(&agent), request, request, &kept(false)).unwrap();
        keeper.log().give(&taken.chat, taken.key, None).unwrap();
        taken
    });
    for (request, state) in [("went", State::Given), ("refused", State::Refused)] {
        let own = vendetta_message_log::Message {
            request: vendetta_protocol::given_source(request),
            why: None,
            content: crate::agents::message_log::part::prompt(1, request.into(), None),
        };
        let mut log = keeper.log();
        let row = log.accept(&taken[0].chat, &own).unwrap();
        log.give(&taken[0].chat, row.key, None).unwrap();
        if state != State::Given {
            log.settle(&taken[0].chat, row.key, state, None).unwrap();
        }
    }
    drop(keeper);
    let mut keeper = desk.giving();
    let states = requests.map(|request| state(request).0);
    let (waits, unsure) = (State::Waiting, State::MayHaveArrived);
    assert_eq!(states, [waits, waits, unsure, waits]);
    // It goes now as any that waits, and names its process, so the next worker follows it.
    let mut send = Sending::kept(inbox::find("first").unwrap().unwrap(), false);
    assert!(send.give(&agent, &start, "").unwrap().is_some());
    drop(send);
    keeper.take_given().unwrap();
    drop(keeper);
    let _keeper = desk.giving();
    assert_eq!(state("first").0, State::Given);
    assert!(inbox::find("first").unwrap().unwrap().its_process_runs());
}

#[test]
fn a_message_given_just_before_its_chat_was_deleted_goes_with_it() {
    let desk = Desk::new("log-given-deleted");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let conversation = vendetta_protocol::conversation_key("", "claude", 1, "", SESSION);
    let taken = inbox::accept(&session_key(&agent), "kept", "words", &kept(false)).unwrap();
    let chat = taken.chat.clone();
    Sending::kept(taken.clone(), false)
        .give(&agent, &start, "")
        .unwrap();
    assert!(!taken.chat_deleted().unwrap());
    Sending::default().give(&agent, &start, "past it").unwrap();
    super::super::forget(&[conversation]).unwrap();
    keeper.delete_noted().unwrap();
    keeper.take_given().unwrap();
    assert!(matches!(keeper.log().chat(&chat), Err(Error::Gone)));
    assert!(keeper.chats.is_empty() && keeper.given.is_empty());
    assert!(keeper.log().chat_of("claude", SESSION).unwrap().is_none());
    assert!(inbox::find("kept").unwrap().is_none());
    assert!(taken.chat_deleted().unwrap());
    // Its conversation goes on in a chat of its own, which nobody deleted.
    let after = inbox::accept(&session_key(&agent), "after", "words", &kept(false)).unwrap();
    assert!(taken.chat_deleted().unwrap() && !after.chat_deleted().unwrap());
}

#[test]
fn a_message_edited_since_it_was_read_goes_only_with_its_new_words() {
    let desk = Desk::new("log-inbox-edited");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, start) = agent(true);
    let taken = inbox::accept(&session_key(&agent), "edited", "words", &kept(false)).unwrap();
    let edited = inbox::edit("edited", "better words").unwrap().unwrap();
    let mut late = Sending::kept(taken, false);
    assert!(late.give(&agent, &start, "").is_err());
    assert_eq!(late.went(), given::Went::No);
    assert_eq!(state("edited").0, State::Waiting);
    assert!(
        Sending::kept(edited, false)
            .give(&agent, &start, "")
            .is_ok()
    );
    assert_eq!(state("edited").0, State::Given);
}

/// Twenty tries while its agent can't take it, over restarts of the worker: each has a number of
/// its own, so what its Mod says of one is never taken for another.
#[test]
fn a_saved_message_tried_again_and_again_is_one_row() {
    let desk = Desk::new("log-inbox-tries");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    inbox::accept(&session_key(&agent), "tried", "words", &kept(false)).unwrap();
    let mut tries = std::collections::HashSet::new();
    for turn in 0..20 {
        if turn % 5 == 4 {
            drop(keeper);
            keeper = desk.giving();
        }
        let mut send = Sending::kept(inbox::find("tried").unwrap().unwrap(), false);
        let id = send.give(&agent, &start, "").unwrap().unwrap();
        send.refused();
        drop(send);
        let given = inbox::find("tried").unwrap().unwrap();
        assert!(given.wait(InputBlockReason::Busy).unwrap());
        // Its Mod took it back, and says so.
        tell(&[], &[&id]);
        keeper.take_given().unwrap();
        keeper.follow_given().unwrap();
        assert_eq!(state("tried").0, State::Waiting);
        assert_eq!(messages(&keeper).len(), 1);
        assert!(tries.insert(id));
    }
    let taken = inbox::find("tried").unwrap().unwrap();
    let mut send = Sending::kept(taken, false);
    let last = send.give(&agent, &start, "").unwrap().unwrap();
    drop(send);
    // An earlier try's fate is not its own.
    tell(
        &[(&given::message_of(&last), "row", 0)],
        &[tries.iter().next().unwrap()],
    );
    desk.write(&[desk.prompt("row", "words", true)]);
    desk.read(&mut keeper);
    assert_eq!(messages(&keeper), [read("row", 0, "tried")]);
}

#[test]
fn a_message_of_the_inbox_is_shown_as_its_row_has_it() {
    let desk = Desk::new("log-inbox-shown");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, start) = agent(true);
    let mut prompts = crate::agents::prompts::Prompts::default();
    // Asked for again by its sender twenty times while its agent is busy, it is one.
    for _ in 0..20 {
        let one = inbox::accept(&session_key(&agent), "shown", "words", &kept(false)).unwrap();
        one.wait(InputBlockReason::Busy).unwrap();
        prompts.keep(&inbox::find("shown").unwrap().unwrap(), 1);
    }
    assert_eq!(inbox::unsettled().unwrap().len(), 1);
    let waits = inbox::find("shown").unwrap().unwrap();
    assert!(!prompts.keep(&waits, 2));
    assert!(prompts.is_kept("shown"));
    assert_eq!(prompts.still_waits("shown"), Some(true));
    // Shown later than it was sent, as after a restart: its row alone says when that was.
    assert!(!prompts.waits_since(&waits.conversation_key(), 0));
    let key = (waits.harness.clone(), waits.session.clone());
    assert!(used::told(&desk.claude, &key, waits.at_ms - 1).unwrap());
    Sending::kept(waits, false)
        .give(&agent, &start, "")
        .unwrap();
    assert!(prompts.keep(&inbox::find("shown").unwrap().unwrap(), 3));
    prompts.was_read("shown", 4);
    // Its row is behind what its bridge said.
    assert!(!prompts.keep(&inbox::find("shown").unwrap().unwrap(), 5));
    assert_eq!(prompts.still_waits("shown"), Some(false));
    // What may have arrived is not known any more.
    let other = inbox::accept(&session_key(&agent), "unsure", "words", &kept(false)).unwrap();
    prompts.keep(&other, 6);
    let mut send = Sending::kept(other, false);
    send.give(&agent, &start, "").unwrap();
    let given = inbox::find("unsure").unwrap().unwrap();
    assert!(given.settle(State::MayHaveArrived, None).unwrap());
    assert!(prompts.keep(&inbox::find("unsure").unwrap().unwrap(), 7));
    assert_eq!(prompts.still_waits("unsure"), None);
}

/// The files of a message are dated ahead while it waits, have their day once it is given, and go
/// with one that never is, or whose chat is deleted. No other file is touched.
#[test]
fn a_messages_files_last_as_long_as_it_needs_them() {
    use std::os::unix::fs::PermissionsExt;
    let desk = Desk::new("log-inbox-files");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let folder = desk.folder.path().join("app.media");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let day = Duration::from_secs(24 * 60 * 60);
    let long_ago = std::time::SystemTime::now() - day * 2;
    let photo = |name: &str| {
        let path = folder.join(name);
        fs::write(&path, "photo").unwrap();
        let file = fs::File::open(&path).unwrap();
        file.set_modified(long_ago).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let accept = |request: &str| {
        let kept = inbox::Kept {
            files: vec![photo(request)],
            ..kept(false)
        };
        let taken = inbox::accept(&session_key(&agent), request, "words", &kept).unwrap();
        // Under its agent's name.
        let files = taken.kept.files.clone();
        assert_ne!(files, kept.files);
        (taken, files)
    };
    let ahead = |files: &[String]| {
        let at = fs::metadata(&files[0]).unwrap().modified().unwrap();
        at.duration_since(std::time::SystemTime::now()).ok()
    };
    let (given, its) = accept("given");
    assert!(ahead(&its).unwrap() > day);
    Sending::kept(given, false)
        .give(&agent, &start, "")
        .unwrap();
    attached::follow(State::Given, &its);
    assert!(ahead(&its).is_none() && attached::are_kept(&its));

    let (cancelled, its) = accept("cancelled");
    assert!(cancelled.settle(State::Cancelled, None).unwrap());
    assert!(!Path::new(&its[0]).exists() && !attached::are_kept(&its));

    let (_, its) = accept("deleted");
    keeper.delete(&key()).unwrap();
    assert!(!Path::new(&its[0]).exists());

    let other = desk.folder.path().join("own.png");
    fs::write(&other, "own").unwrap();
    let other = vec![other.to_str().unwrap().to_owned()];
    assert!(!attached::are_kept(&other));
    attached::follow(State::Cancelled, &other);
    assert!(Path::new(&other[0]).exists());
}

/// A worker that stopped between a message's end and the end of its files removes them when it is
/// back; those of one that waits or was given stay, and one that no message names.
#[test]
fn files_left_by_a_message_that_ended_go_later() {
    use std::os::unix::fs::DirBuilderExt;
    let desk = Desk::new("log-inbox-files-left");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, start) = agent(true);
    let folder = staged::folder();
    let mut made = fs::DirBuilder::new();
    made.recursive(true).mode(0o700).create(&folder).unwrap();
    let day = Duration::from_secs(24 * 60 * 60);
    let dated_ahead = |path: &Path| {
        fs::write(path, "photo").unwrap();
        let file = fs::File::open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() + day * 30)
            .unwrap();
    };
    let accept = |request: &str| {
        let path = folder.join(format!("{request}.png"));
        dated_ahead(&path);
        let kept = inbox::Kept {
            files: vec![path.to_str().unwrap().to_owned()],
            ..kept(false)
        };
        inbox::accept(&session_key(&agent), request, "words", &kept).unwrap()
    };
    let file = |message: &inbox::Message| PathBuf::from(&message.kept.files[0]);
    let (over, waits, given) = (accept("over"), accept("waits"), accept("given"));
    assert!(
        over.settle(State::Cancelled, Some(inbox::HANDED_ON))
            .unwrap()
    );
    assert!(!file(&over).exists());
    dated_ahead(&file(&over));
    let (left, of_given) = (file(&over), file(&given));
    Sending::kept(given, false)
        .give(&agent, &start, "")
        .unwrap();
    let nobodys = folder.join("nobodys.png");
    dated_ahead(&nobodys);

    inbox::keep_files().unwrap();
    assert!(!left.exists());
    assert!(file(&waits).exists() && of_given.exists() && nobodys.exists());
}

#[test]
fn a_command_of_the_inbox_is_its_record_or_has_a_place_of_its_own() {
    let desk = Desk::new("log-inbox-command");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    for (request, text) in [
        ("c1", "/compact now"),
        ("c2", "/mcp"),
        ("c3", "/rename it"),
        ("c4", "/tmp is full"),
    ] {
        let taken = inbox::accept(&session_key(&agent), request, text, &kept(true)).unwrap();
        let id = Sending::kept(taken, false).give(&agent, &start, text);
        assert!(id.unwrap().is_some());
    }
    let mut record = desk.prompt(
        "row",
        "<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args>now</command-args>",
        false,
    );
    record["origin"] = Value::Null;
    // Claude keeps some as lines of the system, and has one it knows no command by as text.
    let mut line = desk.record("line", "system", "", Value::Null);
    line["subtype"] = json!("local_command");
    line["timestamp"].clone_from(&record["timestamp"]);
    line["content"] =
        json!("<command-name>/rename</command-name>\n   <command-args>it</command-args>");
    let plain = desk.prompt("plain", "\u{2060}/tmp is full", true);
    let attempt = inbox::find("c4").unwrap().unwrap().attempt.unwrap();
    tell(&[(&attempt, "plain", 0)], &[]);
    keeper.take_given().unwrap();
    keeper.follow_given().unwrap();
    desk.write(&[record, line, plain]);
    desk.read(&mut keeper);
    for request in ["c1", "c3", "c4"] {
        assert_eq!(state(request).0, State::Read, "{request}");
    }
    let texts: Vec<_> = rows(&keeper).into_iter().map(|row| row.text).collect();
    assert_eq!(texts, ["/compact now", "/rename it", "/tmp is full"]);
    assert_eq!(state("c2").0, State::Given);
    inbox::find("c2").unwrap().unwrap().ran().unwrap();
    assert_eq!(state("c2").0, State::Read);
}

/// As a harness logs one that writes it as any words, a moment before its keeper names the row.
#[test]
fn a_command_logged_as_words_waits_for_its_keepers_word() {
    let desk = Desk::new("log-inbox-command-words");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let taken = inbox::accept(&session_key(&agent), "c1", "/compact", &kept(true)).unwrap();
    let id = Sending::kept(taken, false).give(&agent, &start, "/compact");
    let id = id.unwrap().unwrap();
    desk.write(&[desk.prompt("row", "/compact", false)]);
    desk.read(&mut keeper);
    assert_eq!(state("c1").0, State::Given);
    tell(&[(&id, "row", 0)], &[]);
    keeper.take_given().unwrap();
    keeper.follow_given().unwrap();
    desk.read(&mut keeper);
    assert_eq!(state("c1").0, State::Read);
    assert_eq!(rows(&keeper).len(), 1);
}

#[test]
fn a_message_of_the_inbox_whose_agent_ended_may_have_arrived() {
    let desk = Desk::new("log-inbox-ended");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(false);
    let taken = inbox::accept(&session_key(&agent), "lost", "words", &kept(false)).unwrap();
    inbox::accept(&session_key(&agent), "waits", "words", &kept(false)).unwrap();
    Sending::kept(taken, false)
        .give(&agent, &start, "")
        .unwrap();
    desk.write(&desk.turn("one"));
    drop(keeper);
    keeper = desk.giving();
    keeper.targets = desk.targets_of(false);
    desk.read(&mut keeper);
    keeper.follow_given().unwrap();
    assert_eq!(state("lost").0, State::MayHaveArrived);
    assert_eq!(state("waits").0, State::Waiting);
}

/// Going back and forward, and just after an update, Claude still runs the older Mod.
#[test]
fn a_saved_message_goes_to_no_bridge_that_would_run_it_twice() {
    use crate::agents::interactive::{Inspection, runs_once};
    let desk = Desk::new("log-inbox-older-mod");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, _) = agent(true);
    let taken = inbox::accept(&session_key(&agent), "one", "words", &kept(false)).unwrap();
    let mut bridge = json!({"question": null, "images_supported": false});
    let older: Inspection = serde_json::from_value(bridge.clone()).unwrap();
    bridge["keeps_ids"] = json!(true);
    let now: Inspection = serde_json::from_value(bridge).unwrap();
    for again in [false, true] {
        let saved = Sending::kept(taken.clone(), again);
        assert!(!runs_once(&saved, &older));
        assert!(runs_once(&saved, &now));
    }
    // Any other is given once, whoever takes it.
    assert!(runs_once(&Sending::of(Some("two".into())), &older));
}

/// In a sandbox no log is kept: its host's id is what the agent gets the message under, each time.
#[test]
fn a_message_of_a_sandboxs_host_goes_under_its_id_and_never_to_a_bridge_that_would_run_it_twice() {
    use crate::agents::interactive::{Inspection, runs_once};
    let instance = Instance::new("log-under");
    instance.set_var(vendetta_protocol::SANDBOX_ENV, "demo");
    let _entered = instance.enter();
    let (agent, start) = agent(true);
    let id = "0123456789abcdef0123456789abcdef".to_owned();
    for text in ["words", "/compact"] {
        let mut sending = Sending::under(id.clone());
        assert_eq!(sending.went(), Went::No);
        for _ in 0..2 {
            let given = sending.give(&agent, &start, text).unwrap();
            assert_eq!(given.as_ref(), Some(&id));
        }
        assert_eq!(sending.went(), Went::Yes);
        sending.refused();
        assert_eq!(sending.went(), Went::Refused);
        assert!(sending.row().is_none());
    }
    let mut bridge = json!({"question": null, "images_supported": false});
    let older: Inspection = serde_json::from_value(bridge.clone()).unwrap();
    bridge["keeps_ids"] = json!(true);
    let now: Inspection = serde_json::from_value(bridge).unwrap();
    assert!(!runs_once(&Sending::under(id.clone()), &older));
    assert!(runs_once(&Sending::under(id), &now));
    vendetta_layers_testing::serve();
    let bridged = crate::agents::harness::capabilities(vendetta_layers_testing::BRIDGED);
    assert!(inbox::host_saves(bridged) && !inbox::saves(bridged));
}

/// Its worker says what became of a message that this host gave to a sandbox's agent. With the agent
/// gone, and no more of its transcript to come, one nobody told of may have arrived.
#[test]
fn a_message_to_a_sandboxs_agent_ends_as_the_sandbox_says_or_with_its_agent() {
    use crate::agents::message_log::sandboxes;
    let desk = Desk::new("log-sandbox-given");
    let _entered = desk.instance.enter();
    static ENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    sandboxes::ends_by(|_, _, _| ENDED.load(std::sync::atomic::Ordering::Relaxed));
    desk.instance
        .set_var("VENDETTA_TEST_SANDBOX_COPIED_MS", "0");
    let mut keeper = desk.giving();
    let inner = vendetta_protocol::conversation_key("", "claude", 0, "", SESSION);
    let whole = vendetta_protocol::sandbox_key("demo", &inner).unwrap();
    let agent = crate::agents::prompts::session_agent("claude", 7, &whole).unwrap();
    let give = |keeper: &mut Keeper, request: &str| {
        let message = inbox::accept(&session_key(&agent), request, request, &kept(false)).unwrap();
        let id = Sending::kept(message, false)
            .give(&agent, "11", "")
            .unwrap();
        keeper.take_given().unwrap();
        id.unwrap()
    };
    for (request, says, stands) in [
        ("waiting", Delivery::Waiting, State::Given),
        // Not by its owner: its sandbox was restarted, and it goes to the next agent.
        ("back", Delivery::Cancelled, State::Waiting),
        ("dropped", Delivery::Dropped, State::Refused),
    ] {
        let id = give(&mut keeper, request);
        given::told(
            "demo",
            vec![("another".into(), Delivery::Cancelled), (id, says)],
        );
        keeper.take_given().unwrap();
        keeper.follow_given().unwrap();
        assert_eq!(state(request).0, stands, "{request}");
    }
    // Claude takes a `/word` it doesn't know as text, and nobody names its record: its words tell.
    let message = inbox::accept(&session_key(&agent), "slash", "/tmp is full", &kept(true));
    let message = message.unwrap();
    let id = Sending::kept(message, false)
        .give(&agent, "11", "/tmp is full")
        .unwrap();
    let given = inbox::find("slash").unwrap().unwrap();
    assert!(given.went_to(agent.pid, "11"));
    assert!(!given.went_to(agent.pid, "12") && !given.went_to(agent.pid + 1, "11"));
    keeper.take_given().unwrap();
    let record = |given| vendetta_harness::wire::LogRecord {
        source: "row".into(),
        part: 0,
        ts_ms: chrono::Utc::now().timestamp_millis(),
        said: vendetta_harness::wire::LogSaid::Prompt {
            text: "/tmp is full".into(),
            name: None,
            images: Vec::new(),
            command: false,
            unshown: false,
            given,
        },
    };
    for given in [false, true] {
        let part = vendetta_harness::wire::LogPart {
            path: "t".into(),
            from: 0,
            to: 1,
            mark: 0,
            more: false,
            records: vec![record(given)],
        };
        let tied = keeper.tied(&session_key(&agent), &part).unwrap().unwrap();
        let tied: Vec<_> = tied.into_iter().map(|row| row.id).collect();
        assert_eq!(tied, if given { vec!["slash"] } else { vec![] });
    }
    given::told("demo", vec![(id.unwrap(), Delivery::Dropped)]);
    keeper.take_given().unwrap();
    // Said while this log was not open: heard once it is. Another sandbox has no say.
    let ran = give(&mut keeper, "/usage");
    drop(keeper);
    given::open(false);
    given::told("other", vec![(ran.clone(), Delivery::Cancelled)]);
    given::told("demo", vec![(ran, Delivery::Cancelled)]);
    let mut keeper = desk.giving();
    keeper.take_given().unwrap();
    assert_eq!(state("/usage").0, State::Waiting);
    ENDED.store(true, std::sync::atomic::Ordering::Relaxed);
    keeper.follow_given().unwrap();
    keeper.follow_given().unwrap();
    assert_eq!(state("waiting").0, State::MayHaveArrived);
}

/// An older worker knows no inbox: what the agent then reads it writes as a row of its own.
#[test]
fn what_an_older_worker_saw_read_is_the_message_and_what_it_did_not_see_may_have_arrived() {
    let desk = Desk::new("log-inbox-back");
    let _entered = desk.instance.enter();
    for runs in [true, false] {
        let name = |request: &str| format!("{request}-{runs}");
        let mut keeper = desk.giving();
        let (agent, start) = agent(runs);
        for request in ["read", "unseen"] {
            let words = name(request);
            let taken = inbox::accept(&session_key(&agent), &words, &words, &kept(false)).unwrap();
            Sending::kept(taken, false)
                .give(&agent, &start, "")
                .unwrap();
        }
        keeper.take_given().unwrap();
        // The older one reads without a tie.
        keeper.given.clear();
        let row = format!("row-{runs}");
        desk.write(&[desk.prompt(&row, &name("read"), false)]);
        desk.read(&mut keeper);
        let own = (Some((row.clone(), 0)), None, State::Read);
        assert!(messages(&keeper).contains(&own));
        assert_eq!(state(&name("read")).0, State::Given);
        drop(keeper);

        let mut keeper = desk.giving();
        if runs {
            // Its Mod can't say what became of either.
            let was_read = |request: &str| {
                let message = inbox::find(&name(request)).unwrap().unwrap();
                message.was_read().unwrap()
            };
            assert!(was_read("read"));
            assert!(!was_read("read"));
            assert!(!was_read("unseen"));
            assert_eq!(state(&name("unseen")).0, State::Given);
        } else {
            keeper.targets = desk.targets_of(false);
            desk.read(&mut keeper);
            keeper.follow_given().unwrap();
            assert_eq!(state(&name("unseen")).0, State::MayHaveArrived);
        }
        assert_eq!(state(&name("read")).0, State::Read);
        assert!(messages(&keeper).contains(&read(&row, 0, &name("read"))));
        keeper.given.clear();
    }
}

/// The bridge names the record, whatever its words: also of several that went as one.
#[test]
fn what_an_older_worker_wrote_is_the_message_its_bridge_names() {
    let desk = Desk::new("log-inbox-named");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    let ids = ["alone", "first", "second"].map(|request| {
        let taken = inbox::accept(&session_key(&agent), request, request, &kept(false)).unwrap();
        let mut send = Sending::kept(taken, false);
        send.give(&agent, &start, "").unwrap().unwrap()
    });
    keeper.take_given().unwrap();
    // The older one reads without a tie. The same words were typed too.
    keeper.given.clear();
    desk.write(&[
        desk.prompt("typed", "alone", false),
        desk.prompt("row", "alone", true),
        desk.prompt("both", "first\n\nsecond", true),
    ]);
    desk.read(&mut keeper);
    drop(keeper);

    let mut keeper = desk.giving();
    let [alone, first, second] = &ids;
    tell(
        &[(alone, "row", 0), (first, "both", 0), (second, "both", 1)],
        &[],
    );
    keeper.follow_given().unwrap();
    let all = messages(&keeper);
    assert!(all.contains(&(Some(("typed".into(), 0)), None, State::Read)));
    assert!(all.contains(&read("row", 0, "alone")));
    assert!(all.contains(&read("both", 0, "first")));
    assert!(all.contains(&read("both", 1, "second")));
    assert_eq!(inbox::find("first").unwrap().unwrap().text, "first");
    assert!(keeper.given.is_empty());
}

/// Returns once the clock says a later millisecond.
fn next_ms() {
    let now = || chrono::Utc::now().timestamp_millis();
    let last = now();
    while now() <= last {
        std::hint::spin_loop();
    }
}

/// The owner typed the words of a message that still waited: that is no word of the message.
#[test]
fn words_typed_before_a_saved_message_was_given_are_not_it() {
    let desk = Desk::new("log-inbox-typed");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let given_ms = |request: &str| inbox::find(request).unwrap().unwrap().kept.given_ms;
    let give = |request: &str, runs: bool, again: bool| {
        let message = inbox::find(request).unwrap().unwrap();
        let (agent, start) = agent(runs);
        let mut send = Sending::kept(message, again);
        send.give(&agent, &start, "").unwrap().unwrap()
    };
    let sent = [("runs", true), ("ended", false)];
    for (request, runs) in sent {
        inbox::accept(&session_key(&agent(runs).0), request, request, &kept(false)).unwrap();
        assert!(inbox::waits(request));
        // A record is of a later moment than the message, and of an earlier one than its give.
        next_ms();
        desk.write(&[desk.prompt(&format!("typed-{request}"), request, false)]);
        next_ms();
    }
    desk.read(&mut keeper);
    for (request, runs) in sent {
        let id = give(request, runs, false);
        assert!(!inbox::waits(request));
        let first = given_ms(request).unwrap();
        next_ms();
        // Asked for again it is the same give; given anew it is another.
        assert_eq!(give(request, runs, true), id);
        assert_eq!(given_ms(request), Some(first));
        let message = inbox::find(request).unwrap().unwrap();
        assert!(!message.was_read().unwrap());
        assert_eq!(state(request).0, State::Given);
    }
    drop(keeper);
    let mut keeper = desk.giving();
    keeper.targets = desk.targets_of(false);
    desk.read(&mut keeper);
    keeper.follow_given().unwrap();
    assert_eq!(state("ended").0, State::MayHaveArrived);
    for (request, _) in sent {
        let typed = (Some((format!("typed-{request}"), 0)), None, State::Read);
        assert!(messages(&keeper).contains(&typed));
    }
    let first = given_ms("runs").unwrap();
    let message = inbox::find("runs").unwrap().unwrap();
    assert!(message.wait(InputBlockReason::Busy).unwrap());
    give("runs", true, false);
    assert!(given_ms("runs").unwrap() > first);
}

/// The Mod says of each message taken back only that it was. The log hears it before the restart
/// marks its row, or the worker died before it could: it waits, and goes once more, as a new try.
#[test]
fn a_message_taken_back_waits_unless_its_owner_cancelled_it() {
    for dies in [false, true] {
        let desk = Desk::new("log-taken-back");
        let _entered = desk.instance.enter();
        let mut keeper = desk.giving();
        let (agent, start) = agent(true);
        let give = |request: &str| {
            let message = inbox::find(request).unwrap().unwrap();
            let mut send = Sending::kept(message, false);
            send.give(&agent, &start, "").map(Option::unwrap)
        };
        let ids = ["restarted", "cancelled"].map(|request| {
            inbox::accept(&session_key(&agent), request, request, &kept(false)).unwrap();
            give(request).unwrap()
        });
        let [restarted, cancelled] =
            ["restarted", "cancelled"].map(|request| inbox::find(request).unwrap().unwrap());
        assert!(cancelled.cancels().unwrap());
        // Asked for again under its id, it is still its owner's to have cancelled; nor does it go
        // another way.
        let mut again = Sending::kept(cancelled.clone(), true);
        assert_eq!(
            again.give(&agent, &start, "").unwrap().as_ref(),
            Some(&ids[1])
        );
        drop(again);
        assert!(give("cancelled").is_err());
        if dies {
            drop(keeper);
            keeper = desk.giving();
        }
        tell_taken_back(&ids);
        keeper.take_given().unwrap();
        keeper.follow_given().unwrap();
        assert_eq!(state("restarted"), (State::Waiting, None));
        assert_eq!(state("cancelled"), (State::Cancelled, None));
        // What the one who took it back read before is no word on it now.
        assert!(!restarted.wait(InputBlockReason::Ended).unwrap());
        assert!(!restarted.cancels().unwrap());
        // Given to the new process, the old try's fate is not its own.
        let second = give("restarted").unwrap();
        assert_ne!(second, ids[0]);
        keeper.take_given().unwrap();
        keeper.follow_given().unwrap();
        assert_eq!(state("restarted").0, State::Given);
        let open = inbox::unsettled().unwrap();
        assert_eq!(open.len(), 1);
    }
}

/// Whatever becomes of a saved message, the history and the log do not differ by it.
#[test]
fn no_saved_message_is_a_difference_while_it_waits_or_after() {
    let desk = Desk::new("log-inbox-compared");
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let (agent, start) = agent(true);
    desk.write(&[desk.prompt("typed", "typed", false)]);
    desk.read(&mut keeper);
    let same = |keeper: &mut Keeper, when: &str| {
        keeper.check(&desk.claude, &key()).unwrap();
        for kind in [findings::Kind::History, findings::Kind::Words] {
            let found = constant::found(|found| found.of(kind));
            assert!(found.is_empty(), "{when}: {kind:?}");
        }
    };
    let requests = [
        "read",
        "/tmp is full",
        "/mcp",
        "edited",
        "taken back",
        "waits",
    ];
    for request in requests {
        let command = kept(request.starts_with('/'));
        inbox::accept(&session_key(&agent), request, request, &command).unwrap();
    }
    same(&mut keeper, "they wait");
    inbox::edit("edited", "other words").unwrap().unwrap();
    let message = |request: &str| inbox::find(request).unwrap().unwrap();
    assert!(
        message("taken back")
            .settle(State::Cancelled, None)
            .unwrap()
    );
    let ids = ["read", "/tmp is full", "/mcp", "edited"].map(|request| {
        let mut send = Sending::kept(message(request), false);
        send.give(&agent, &start, "").unwrap().unwrap()
    });
    keeper.take_given().unwrap();
    same(&mut keeper, "they are given");
    tell(
        &[
            (&ids[0], "one", 0),
            (&ids[1], "two", 0),
            (&ids[3], "three", 0),
        ],
        &[],
    );
    desk.write(&[
        desk.prompt("one", "read", true),
        desk.prompt("two", "\u{2060}/tmp is full", true),
        desk.prompt("three", "other words", true),
    ]);
    desk.read(&mut keeper);
    message("/mcp").ran().unwrap();
    for request in ["read", "/tmp is full", "/mcp", "edited"] {
        assert_eq!(state(request).0, State::Read, "{request}");
    }
    assert_eq!(state("waits").0, State::Waiting);
    assert_eq!(desk.apps().len(), 4);
    same(&mut keeper, "they were read");
}

/// Codex, whose own record keeps the name a message was given under.
struct Named {
    desk: Desk,
    codex: Served,
    key: Key,
}

impl Named {
    fn new(name: &str) -> Self {
        Self {
            desk: Desk::new(name),
            codex: Served::unguarded(&vendetta_harness_codex::Codex),
            key: ("codex".into(), SESSION.into()),
        }
    }

    fn keeper(&self) -> Keeper {
        let mut keeper = self.desk.giving();
        let target = keeper.targets.pop_first().unwrap().1;
        keeper.targets.insert(self.key.clone(), target);
        keeper.asks = |_, _| None;
        keeper
    }

    fn agent(runs: bool) -> (Agent, String) {
        let (agent, start) = agent(runs);
        let agent = crate::agents::prompts::session_agent("codex", agent.pid, SESSION).unwrap();
        (agent, start)
    }

    fn header(&self) -> Value {
        json!({"type": "session_meta", "payload": {
            "id": SESSION, "cwd": self.desk.folder.path(), "source": "cli"}})
    }

    fn prompt(text: &str, name: Option<&str>) -> Value {
        let mut item = json!({"type": "UserMessage", "content": [{"type": "text", "text": text}]});
        if let Some(name) = name {
            item["client_id"] = name.into();
        }
        json!({"type": "event_msg", "timestamp": chrono::Utc::now().to_rfc3339(),
            "payload": {"type": "item_completed", "item": item}})
    }

    fn read(&self, keeper: &mut Keeper) {
        while keeper.read_on(&self.codex, &self.key).unwrap() {}
    }

    /// Each message's name and state, in order.
    fn messages(&self, keeper: &Keeper) -> Vec<(Option<String>, State)> {
        let page = keeper.log().page(&keeper.chats[&self.key].id, None, 1000);
        let page = page.unwrap();
        let rows = page.rows.into_iter().chain(page.waiting);
        let rows = rows.filter(|row| row.kind == Kind::Message);
        rows.map(|row| (row.request, row.state.unwrap())).collect()
    }
}

#[test]
fn equal_messages_are_the_ones_their_records_name_also_for_the_worker_after() {
    let named = Named::new("log-named");
    let _entered = named.desk.instance.enter();
    let mut keeper = named.keeper();
    let (codex, start) = Named::agent(true);
    let ids: Vec<String> = (0..3)
        .map(|_| {
            let mut send = Sending::default();
            let name = send.name(&codex, "same").unwrap();
            send.note(&codex, &start, "same", name).unwrap()
        })
        .collect();
    // The second was taken first, beside one typed there in the same words.
    named.desk.write(&[
        named.header(),
        Named::prompt("same", Some(&ids[1])),
        Named::prompt("same", Some(&ids[0])),
    ]);
    named.read(&mut keeper);
    let read = |id: &str| (Some(id.to_owned()), State::Read);
    let given = (Some(ids[2].clone()), State::Given);
    let all = named.messages(&keeper);
    assert_eq!(all, [read(&ids[1]), read(&ids[0]), given]);
    drop(keeper);
    let mut keeper = named.keeper();
    named.desk.write(&[
        Named::prompt("same", Some(&ids[2])),
        Named::prompt("same", Some("another client's")),
    ]);
    named.read(&mut keeper);
    let all = named.messages(&keeper);
    let another = (None, State::Read);
    assert_eq!(all, [read(&ids[1]), read(&ids[0]), read(&ids[2]), another]);
}

/// Read before it is noted, a record would become a row beside the message's own.
#[test]
fn a_record_waits_while_its_message_is_still_on_its_way() {
    let named = Named::new("log-named-going");
    let _entered = named.desk.instance.enter();
    let mut keeper = named.keeper();
    let (codex, start) = Named::agent(true);
    let mut send = Sending::default();
    let name = send.name(&codex, "words").unwrap();
    let id = name.id.clone();
    named
        .desk
        .write(&[named.header(), Named::prompt("words", Some(&id))]);
    named.read(&mut keeper);
    assert!(!keeper.chats.contains_key(&named.key));
    send.note(&codex, &start, "words", name).unwrap();
    named.read(&mut keeper);
    let read = (Some(id), State::Read);
    assert_eq!(named.messages(&keeper), std::slice::from_ref(&read));
    // One its harness left to be typed was never noted: its record's row is all there is of it.
    let mut typed = Sending::default();
    drop(typed.name(&codex, "typed").unwrap());
    drop(typed);
    named.desk.write(&[Named::prompt("typed", None)]);
    named.read(&mut keeper);
    let typed = (None, State::Read);
    assert_eq!(named.messages(&keeper), [read, typed]);
}

/// Codex forgets what a stopped turn had not read, and nothing says so but the stop.
#[test]
fn what_a_stopped_turn_never_read_is_dropped_after_a_while() {
    let named = Named::new("log-named-stopped");
    let _entered = named.desk.instance.enter();
    let mut keeper = named.keeper();
    let (codex, start) = Named::agent(true);
    let give = |text: &str| {
        let mut send = Sending::default();
        let name = send.name(&codex, text).unwrap();
        send.note(&codex, &start, text, name).unwrap()
    };
    // Later than what was given before it, and earlier than what is given after.
    let stop = || {
        next_ms();
        let at = chrono::Utc::now();
        next_ms();
        json!({"type": "event_msg", "timestamp": at.to_rfc3339(),
            "payload": {"type": "turn_aborted", "reason": "interrupted"}})
    };
    let is = |id: &str, state| (Some(id.to_owned()), state);
    let wait = |keeper: &mut Keeper| {
        let open = &mut keeper.given.get_mut(&named.key).unwrap().open;
        for stopped in open.iter_mut().filter_map(|open| open.stopped.as_mut()) {
            *stopped -= Duration::from_secs(11);
        }
    };
    let (lost, next) = (give("lost"), give("next"));
    named.desk.write(&[named.header(), stop()]);
    named.read(&mut keeper);
    keeper.follow_given().unwrap();
    let given = [is(&lost, State::Given), is(&next, State::Given)];
    assert_eq!(named.messages(&keeper), given);
    // Given as the turn ended, one began the next.
    named.desk.write(&[Named::prompt("next", Some(&next))]);
    let after = give("after");
    // Its record may be in what is not read yet.
    wait(&mut keeper);
    keeper.follow_given().unwrap();
    assert!(named.messages(&keeper).contains(&is(&lost, State::Given)));
    named.read(&mut keeper);
    keeper.follow_given().unwrap();
    let row = |keeper: &Keeper, id: &str| keeper.log().sent(id).unwrap().unwrap();
    let states = [&lost, &next, &after].map(|id| row(&keeper, id).state.unwrap());
    assert_eq!(states, [State::Refused, State::Read, State::Given]);
    assert_eq!(row(&keeper, &lost).why.as_deref(), Some("dropped"));
    // A worker that starts between the stop and its end finds the stop in the log.
    named.desk.write(&[stop()]);
    named.read(&mut keeper);
    drop(keeper);
    let mut keeper = named.keeper();
    named.read(&mut keeper);
    keeper.follow_given().unwrap();
    wait(&mut keeper);
    keeper.follow_given().unwrap();
    assert_eq!(row(&keeper, &after).state, Some(State::Refused));
    // Read after all, it is that.
    named.desk.write(&[Named::prompt("after", Some(&after))]);
    named.read(&mut keeper);
    assert_eq!(row(&keeper, &after).state, Some(State::Read));
}

#[test]
fn of_two_records_that_name_one_message_it_is_the_first() {
    let named = Named::new("log-named-twice");
    let _entered = named.desk.instance.enter();
    let mut keeper = named.keeper();
    let (codex, start) = Named::agent(true);
    let mut send = Sending::default();
    let name = send.name(&codex, "words").unwrap();
    let id = send.note(&codex, &start, "words", name).unwrap();
    let record = || Named::prompt("words", Some(&id));
    named.desk.write(&[named.header(), record(), record()]);
    named.read(&mut keeper);
    named.desk.write(&[record()]);
    named.read(&mut keeper);
    let another = (None, State::Read);
    let read = (Some(id.clone()), State::Read);
    assert_eq!(named.messages(&keeper), [read, another.clone(), another]);
}

#[test]
fn a_chat_the_log_does_not_take_leaves_the_others_theirs() {
    let named = Named::new("log-named-refused");
    let _entered = named.desk.instance.enter();
    drop(named.keeper());
    let refuse = "CREATE TRIGGER refuse BEFORE INSERT ON row WHEN new.text = 'refused'
                      BEGIN SELECT raise(ABORT, 'refused'); END";
    let database = || rusqlite::Connection::open(directory().join("log.db")).unwrap();
    database().execute_batch(refuse).unwrap();
    let mut keeper = named.keeper();
    named
        .desk
        .write(&[named.header(), Named::prompt("refused", None)]);
    assert!(!keeper.read_first(&named.codex, &named.key).unwrap());
    assert!(named.messages(&keeper).is_empty());
    // Not before its time, and ever later.
    keeper.look(|_, _| true);
    assert!(keeper.queue.is_empty());
    assert!(!keeper.read_first(&named.codex, &named.key).unwrap());
    assert_eq!(keeper.unread[&named.key].1, Duration::from_secs(60));
    // The log is as well as it was.
    let other = Entry {
        source: Source {
            id: "other".into(),
            part: 0,
        },
        kind: Kind::Reply,
        request: None,
        content: Content::default(),
    };
    let chat = keeper.chats[&named.key].id.clone();
    keeper.log().append(&chat, &[other], None).unwrap();
    drop(keeper);
    database().execute_batch("DROP TRIGGER refuse").unwrap();
    let mut keeper = named.keeper();
    assert!(!keeper.read_first(&named.codex, &named.key).unwrap());
    assert_eq!(named.messages(&keeper), [(None, State::Read)]);
    assert!(keeper.unread.is_empty());
}

fn update(says: &str) -> (String, inbox::Kept) {
    use crate::agents::relay::{About, Part};
    let opening = vendetta_protocol::prompt_lines::TEAM_UPDATE;
    let text = format!("{opening}\n\n- {says}");
    let about = About {
        from: opening.len() + 1,
        to: text.len(),
        members: vec![(says.to_owned(), says.to_owned())],
        part: Part::News,
    };
    let kept = inbox::Kept {
        origin: vendetta_protocol::prompt_lines::Own::TeamUpdate.origin(),
        owners: false,
        about: vec![about],
        ..kept(false)
    };
    (text, kept)
}

#[test]
fn an_update_joins_the_one_that_waits_and_never_one_that_is_being_given() {
    let desk = Desk::new("log-updates-join");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, start) = agent(true);
    let key = session_key(&agent);
    let (one, kept) = update("one");
    let taken = inbox::accept(&key, "update-1", &one, &kept).unwrap();
    // Read by the thread that is about to give it, as the next one comes.
    let (two, its) = update("two");
    let both = inbox::join(&key, &two, &its).unwrap().unwrap();
    assert_eq!(both.request, "update-1");
    assert!(both.text.contains("- one") && both.text.contains("- two"));
    assert_eq!(both.kept.about.len(), 2);
    // Its words are others now: nothing goes, and it is read anew.
    let mut early = Sending::kept(taken.clone(), false);
    assert!(early.give(&agent, &start, &one).is_err());
    assert_eq!(state("update-1").0, State::Waiting);
    // Nor is it over, or cut, by what was read before.
    assert!(!inbox::over(&taken).unwrap());
    assert!(inbox::rewrite(&taken, "cut", Vec::new()).unwrap().is_none());
    // On its way it takes no more: the next has a row of its own.
    let mut send = Sending::kept(both.clone(), false);
    send.give(&agent, &start, &both.text).unwrap().unwrap();
    let (three, its) = update("three");
    assert!(inbox::join(&key, &three, &its).unwrap().is_none());
    assert!(!inbox::over(&both).unwrap());
    inbox::accept(&key, "update-3", &three, &its).unwrap();
    assert_eq!(state("update-3").0, State::Waiting);
    // Behind another's message it has one too, so that their order stays.
    let owners = self::kept(false);
    inbox::accept(&key, "device-1", "words", &owners).unwrap();
    let (four, its) = update("four");
    assert!(inbox::join(&key, &four, &its).unwrap().is_none());
    drop(send);
}

#[test]
fn a_chat_whose_agent_ended_in_its_turn_is_told_of_a_message_it_was_not_given() {
    let desk = Desk::new("log-lost");
    let _entered = desk.instance.enter();
    let _keeper = desk.giving();
    let (agent, _) = agent(true);
    let key = session_key(&agent);
    let lost = |pid| {
        crate::terminals::headless::tell_lost(&vendetta_harness::native::Kept {
            provider: key.0.clone(),
            pid,
            start: "1".into(),
            session: key.1.clone(),
            running: true,
            unread: Vec::new(),
            rows: Vec::new(),
            half: false,
            parts: Value::Null,
        });
        let notes = crate::agents::annotations::notes().notes;
        notes.last().unwrap().text.clone()
    };
    let ended = "claude ended in the middle of its turn.";
    assert_eq!(lost(11), ended);
    inbox::accept(&key, "device-1", "words", &kept(false)).unwrap();
    let waits = "What waited for it goes with your next message.";
    assert_eq!(lost(12), format!("{ended} {waits}"));
}

/// What the keeper of `agent`, which ended in its turn, noted of its messages: the file of that.
pub(super) fn noted(agent: &(Agent, String), unread: Vec<String>, rows: Vec<StoredRow>) -> PathBuf {
    let folder = vendetta_harness::native::keep_directory();
    fs::create_dir_all(&folder).unwrap();
    let noted = folder.join("one.json");
    let (provider, session) = session_key(&agent.0);
    let left = vendetta_harness::native::Kept {
        provider,
        pid: agent.0.pid,
        start: agent.1.clone(),
        session,
        running: true,
        unread,
        rows,
        half: false,
        parts: Value::Null,
    };
    fs::write(&noted, serde_json::to_vec(&left).unwrap()).unwrap();
    noted
}

/// A message given to an agent without a terminal, which ended before it read it, as its keeper
/// noted: the file of that.
fn left_unread(desk: &Desk, keeper: &mut Keeper) -> PathBuf {
    let (agent, start) = agent(false);
    let key = session_key(&agent);
    let taken = inbox::accept(&key, "left", "words", &kept(false)).unwrap();
    let id = Sending::kept(taken, false).give(&agent, &start, "");
    keeper.take_given().unwrap();
    assert_eq!(state("left").0, State::Given);
    desk.read(keeper);
    keeper.targets = desk.targets_of(false);
    noted(&(agent, start), vec![id.unwrap().unwrap()], Vec::new())
}

fn said_of_lost() -> Vec<String> {
    let notes = crate::agents::annotations::notes().notes.into_iter();
    notes.map(|note| note.text).collect()
}

const LOST: &str = "claude ended in the middle of its turn. What waited for it goes with your next \
                    message.";

#[test]
fn a_message_its_agent_left_unread_waits_again_when_the_log_looks_first() {
    let desk = Desk::new("log-left-looks");
    desk.instance
        .set_var("XDG_RUNTIME_DIR", desk.folder.path().join("run"));
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let noted = left_unread(&desk, &mut keeper);
    let look = |keeper: &mut Keeper| {
        for _ in 0..3 {
            desk.read(keeper);
            keeper.follow_given().unwrap();
        }
    };
    look(&mut keeper);
    assert_eq!(state("left").0, State::Given, "its keeper's note is there");
    crate::terminals::headless::tend();
    assert!(!noted.exists());
    assert_eq!(said_of_lost(), [LOST]);
    look(&mut keeper);
    assert_eq!(state("left").0, State::Given, "said, and not heard yet");
    keeper.take_given().unwrap();
    look(&mut keeper);
    assert_eq!(state("left").0, State::Waiting);
}

#[test]
fn a_message_its_agent_left_unread_waits_again_when_the_log_opens_last() {
    let desk = Desk::new("log-left-opens");
    desk.instance
        .set_var("XDG_RUNTIME_DIR", desk.folder.path().join("run"));
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let noted = left_unread(&desk, &mut keeper);
    // The worker starts again, and lists its agents before its log is open.
    drop(keeper);
    given::open(false);
    inbox::expected();
    crate::terminals::headless::tend();
    assert!(noted.exists() && said_of_lost().is_empty());
    let mut keeper = desk.giving();
    keeper.targets = desk.targets_of(false);
    for _ in 0..3 {
        desk.read(&mut keeper);
        keeper.follow_given().unwrap();
    }
    assert_eq!(state("left").0, State::Given);
    crate::terminals::headless::tend();
    assert!(!noted.exists());
    assert_eq!(said_of_lost(), [LOST]);
    keeper.take_given().unwrap();
    keeper.follow_given().unwrap();
    assert_eq!(state("left").0, State::Waiting);
}

#[test]
fn a_chat_is_told_of_a_message_left_unread_though_no_turn_was_lost() {
    let desk = Desk::new("log-left-rests");
    desk.instance
        .set_var("XDG_RUNTIME_DIR", desk.folder.path().join("run"));
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let noted = left_unread(&desk, &mut keeper);
    let kept = fs::read(&noted).unwrap();
    let mut kept: vendetta_harness::native::Kept = serde_json::from_slice(&kept).unwrap();
    kept.running = false;
    fs::write(&noted, serde_json::to_vec(&kept).unwrap()).unwrap();
    crate::terminals::headless::tend();
    assert!(!noted.exists());
    let said = "claude ended. What waited for it goes with your next message.";
    assert_eq!(said_of_lost(), [said]);
}

/// An agent without a terminal took two messages of the same words, and ended before the log read
/// its transcript, whose records name none: the ids of the messages, and its keeper's note.
fn left_stored(desk: &Desk, keeper: &mut Keeper) -> ([String; 2], PathBuf) {
    let agent = agent(false);
    let ids = ["one", "two"].map(|_| give(keeper, &agent, "same words"));
    keeper.targets = desk.targets_of(false);
    for row in ["u1", "u2"] {
        desk.write(&[desk.prompt(row, "same words", false)]);
    }
    // The other way round than they were given: only its keeper can tell.
    let rows = [(&ids[1], "u1"), (&ids[0], "u2")].map(|(id, row)| StoredRow {
        id: id.clone(),
        row: row.into(),
        part: 0,
    });
    let noted = noted(&agent, Vec::new(), rows.into());
    (ids, noted)
}

#[test]
fn a_message_is_the_row_its_ended_agents_keeper_noted() {
    for stopped in [false, true] {
        let desk = Desk::new("log-stored");
        desk.instance
            .set_var("XDG_RUNTIME_DIR", desk.folder.path().join("run"));
        let _entered = desk.instance.enter();
        let mut keeper = desk.giving();
        let ([one, two], noted) = left_stored(&desk, &mut keeper);
        if stopped {
            let boot = vendetta_protocol_rt::process::boot_id();
            let process = vendetta_protocol::process_key(boot, "claude", u32::MAX, "99");
            let by = vendetta_protocol::rpc::agents::EndedBy::Stopped;
            crate::agents::stopping::set_ended(&process, Some(by));
        }
        desk.read(&mut keeper);
        let given = [one.clone(), two.clone()].map(|id| (None, Some(id), State::Given));
        assert_eq!(messages(&keeper), given, "its keeper's note is there");
        crate::terminals::headless::tend();
        assert!(!noted.exists());
        assert_eq!(said_of_lost().is_empty(), stopped);
        desk.read(&mut keeper);
        assert_eq!(
            messages(&keeper),
            [read("u1", 0, &two), read("u2", 0, &one)]
        );
    }
}

#[test]
fn the_rows_an_ended_agents_keeper_noted_stay_until_the_log_opens() {
    let desk = Desk::new("log-stored-opens");
    desk.instance
        .set_var("XDG_RUNTIME_DIR", desk.folder.path().join("run"));
    let _entered = desk.instance.enter();
    let mut keeper = desk.giving();
    let ([one, two], noted) = left_stored(&desk, &mut keeper);
    // The worker starts again, and lists its agents before its log is open.
    drop(keeper);
    given::open(false);
    inbox::expected();
    crate::terminals::headless::tend();
    assert!(noted.exists() && said_of_lost().is_empty());
    let mut keeper = desk.giving();
    keeper.targets = desk.targets_of(false);
    crate::terminals::headless::tend();
    assert!(!noted.exists());
    desk.read(&mut keeper);
    assert_eq!(
        messages(&keeper),
        [read("u1", 0, &two), read("u2", 0, &one)]
    );
}
