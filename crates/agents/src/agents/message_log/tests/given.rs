//! Tests for messages given to an agent: which row each is, and what becomes of one with none.

use super::*;
use crate::agents::message_log::{Sending, give_up, given};
use std::sync::Mutex;
use vendetta_harness::native::StoredRow;
use vendetta_message_log::State;

vendetta_instance::instance_local! {
    /// What the bridge says when it is asked; none while it does not answer.
    static TOLD: Mutex<Option<(Vec<StoredRow>, Vec<String>)>> = const { Mutex::new(None) };
}

fn told(_: &Agent, _: &str) -> Option<Told> {
    let (rows, dropped) = TOLD.lock().unwrap().clone()?;
    let fates = dropped.into_iter();
    Some(Told {
        fates: fates
            .map(|id| (id, crate::agents::prompts::Delivery::Dropped))
            .collect(),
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
    let dropped = dropped.iter().map(|id| (*id).into());
    *TOLD.lock().unwrap() = Some((rows.collect(), dropped.collect()));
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
    // Nobody writes it while this waits: it goes all the same.
    let id = send.give(agent, start, text).unwrap();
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
    for _ in 0..20 {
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
    let give = |text| Sending::default().give(&agent, &start, text);
    assert_eq!(give("words"), None);
    given::open(true);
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
