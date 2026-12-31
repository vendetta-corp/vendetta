//! What is asked of the members, when, and what comes back of it.

use crate::world::{ID, Life, key};
use vendetta_group_host::Message;
use vendetta_message_log::NewFile;
use vendetta_protocol::rpc::group_chats::AskIs;

#[test]
fn a_message_is_asked_and_its_reply_is_copied_and_told_once() {
    let life = Life::group_of(&["Api", "Web"]);
    life.send("@Api what is new?");
    assert!(life.asked("Api", 1).contains("what is new?"));
    life.replies("Api", "All is well.");
    let group = life.until_group(|group| group.asks[0].state == AskIs::Answered);
    assert!(group.members.iter().all(|member| !member.busy));
    assert_eq!(life.words(), ["@Api what is new?", "All is well."]);
    life.until(|world| !world.alerts.is_empty());
    assert_eq!(life.alerts(), ["Api replied to you."]);
    let world = life.shared.0.lock().unwrap();
    assert!(
        world.agents[&key("Web")].turns.is_empty(),
        "nobody asked it"
    );
}

#[test]
fn an_agent_asks_another_and_the_owner_hears_of_the_last_reply() {
    let life = Life::group_of(&["Api", "Web"]);
    life.send("@Api start");
    life.asked("Api", 1);
    life.replies("Api", "@Web your part?");
    assert!(life.asked("Web", 1).contains("your part?"));
    life.replies("Web", "Done.");
    life.until(|world| world.alerts.len() == 2);
    assert_eq!(
        life.alerts(),
        ["Api replied to you.", "Web replied. Nothing else runs."]
    );
}

#[test]
fn a_call_whose_answer_is_lost_is_made_again_under_its_id() {
    let life = Life::group_of(&["Api"]);
    life.shared.0.lock().unwrap().lose = Some("group_turn");
    life.send("@Api go");
    life.until(|world| world.count("group_turn") == 2);
    life.asked("Api", 1);
    life.replies("Api", "Went.");
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
}

#[test]
fn what_is_asked_of_a_worker_that_is_down_goes_once_it_is_back() {
    let life = Life::group_of(&["Api"]);
    life.shared.0.lock().unwrap().down = true;
    life.send("@Api go");
    life.until(|world| world.count("group_turn") > 2);
    assert_eq!(life.asks()[0].state, AskIs::Waiting);
    life.shared.0.lock().unwrap().down = false;
    life.asked("Api", 1);
}

#[test]
fn a_member_that_moved_is_asked_only_once_its_old_worker_can_do_nothing_late() {
    let life = Life::group_of(&["ana", "ben"]);
    life.instance.set_var("VENDETTA_TEST_GROUP_CALL_MS", "30");
    life.shared.0.lock().unwrap().hangs = Some("group_turn");
    life.send("@ana Build it");
    life.until(|world| world.count("group_turn") == 1);
    {
        // The chat goes to another worker, whose calls are answered.
        let mut world = life.shared.0.lock().unwrap();
        for agent in world.agents.values_mut() {
            agent.line = "new".into();
        }
    }
    life.groups.connected("new");
    life.send("@ben And you?");
    let asked_at_new = |world: &crate::world::World, name: &str| {
        let calls = world.calls.iter().zip(&world.asked_at);
        let new = calls.filter(|(_, line)| *line == "new");
        new.filter(|((_, params), _)| params["agent"] == key(name))
            .count()
    };
    // Ana's was made first, and would be made again as often as ben's.
    life.until(|world| asked_at_new(world, "ben") >= 3);
    assert_eq!(asked_at_new(&life.shared.0.lock().unwrap(), "ana"), 0);

    life.shared.0.lock().unwrap().hangs = None;
    life.shared.1.notify_all();
    assert!(life.asked("ana", 1).contains("Build it"));
    assert!(asked_at_new(&life.shared.0.lock().unwrap(), "ana") > 0);
}

#[test]
fn a_member_joins_only_once_no_older_list_can_put_it_out() {
    let life = Life::of(&["Api", "Far"]);
    life.instance.set_var("VENDETTA_TEST_GROUP_CALL_MS", "30");
    life.until(|world| world.count("group_kept") == 1);
    {
        let mut world = life.shared.0.lock().unwrap();
        world.agents.get_mut(&key("Far")).unwrap().line = "far".into();
        (world.hangs, world.late) = (Some("group_kept"), true);
    }
    life.groups.connected("");
    life.until(|world| world.count("group_kept") == 2);
    life.create(&["Api", "Far"]).unwrap();
    life.shared.0.lock().unwrap().down = true;
    life.send("@Api @Far go");
    // Nobody waits for that list any more by the time the other worker was tried so often.
    let far = |world: &crate::world::World| {
        let lines = world.asked_at.iter();
        lines.filter(|line| *line == "far").count()
    };
    let before = far(&life.shared.0.lock().unwrap());
    life.until(|world| far(world) >= before + 5);
    let joined = |world: &crate::world::World| {
        let mut calls = world.calls.iter().zip(&world.asked_at);
        calls.any(|((_, params), line)| line.is_empty() && params.get("join").is_some())
    };
    assert!(!joined(&life.shared.0.lock().unwrap()));

    // Its worker takes it up now, and it names no group.
    {
        let mut world = life.shared.0.lock().unwrap();
        (world.hangs, world.down) = (None, false);
    }
    life.shared.1.notify_all();
    assert!(life.asked("Api", 1).contains("go"));
    let world = life.shared.0.lock().unwrap();
    assert_eq!(world.agents[&key("Api")].member, Some(1));
}

#[test]
fn while_groups_are_kept_elsewhere_nothing_is_asked_or_due() {
    let life = Life::group_of(&["Api"]);
    let set = |elsewhere| life.shared.0.lock().unwrap().elsewhere = elsewhere;
    set(true);
    life.send("@Api go");
    let before = life.calls();
    assert!(!life.groups.waits());
    for _ in 0..3 {
        life.groups.log_opened();
        life.listed("Api", "running");
    }
    assert_eq!(life.asks()[0].state, AskIs::Waiting);
    assert_eq!(life.calls(), before);
    set(false);
    life.groups.connected("");
    life.asked("Api", 1);
}

#[test]
fn a_restart_goes_on_with_a_turn_and_copies_its_reply_once() {
    let mut life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.until_group(|group| group.asks[0].state == AskIs::Given);
    life.dies();
    life.with_turn("Api", |turn| {
        turn.state = "over";
        turn.reply = Some("While you were away.".into());
    });
    life.lives();
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    life.restarts();
    life.until_group(|group| group.out_of_use.is_none());
    assert_eq!(life.words(), ["@Api go", "While you were away."]);
    life.asked("Api", 1);
}

#[test]
fn an_idle_group_asks_nothing() {
    let life = Life::group_of(&["Api"]);
    life.send("Nobody is asked by this.");
    life.until_nothing_waits();
    let before = life.calls();
    for state in ["running", "idle"] {
        life.listed("Api", state);
        life.groups.grew("", &[key("Api")]);
    }
    life.groups.log_opened();
    // What comes after all that is the only call.
    life.send("@Api now");
    life.asked("Api", 1);
    let mut after = life.calls();
    assert_eq!(after.remove("group_turn"), Some(1));
    assert_eq!(after, before);
}

#[test]
fn who_looks_for_changes_rests_until_a_group_waits() {
    let life = Life::of(&["Api"]);
    let (woken, wakes) = std::sync::mpsc::channel();
    let groups = life.groups.clone();
    vendetta_instance::spawn(move || {
        groups.rest_until_waits();
        woken.send(()).unwrap();
    });
    life.groups.log_opened();
    life.groups.listed("", &[]);
    assert!(wakes.try_recv().is_err());
    // It waits for the agent to join.
    life.create(&["Api"]).unwrap();
    let limit = std::time::Duration::from_secs(20);
    wakes.recv_timeout(limit).unwrap();
}

#[test]
fn a_turn_is_read_when_its_agent_changes_and_not_while_it_writes() {
    let life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.until_group(|group| group.asks[0].state == AskIs::Given);
    life.listed("Api", "running");
    life.until(|world| world.count("group_read") == 1);
    life.groups.grew("", &[key("Api")]);
    life.listed("Api", "running");
    life.replies("Api", "Done.");
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    assert_eq!(life.calls()["group_read"], 2);
}

#[test]
fn a_member_whose_chat_is_deleted_leaves_and_what_it_said_stays() {
    let life = Life::group_of(&["Api", "Web"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.replies("Api", "Said.");
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    life.groups.gone("", [key("Api")]);
    let group = life.until_group(|group| group.members[0].left);
    assert!(!group.members[1].left);
    assert_eq!(life.words(), ["@Api go", "Said."]);
}

#[test]
fn a_row_names_the_row_it_answers() {
    let life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.replies("Api", "Done.");
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    let reply = life.rows()[2].n;
    let message = Message {
        client_id: "back".into(),
        text: "Thanks".into(),
        re: reply,
        files: Vec::new(),
    };
    life.ask(|groups| groups.send(ID, message)).unwrap();
    let rows = life.rows();
    let about: Vec<_> = rows.iter().map(|row| row.about).collect();
    assert_eq!(about, [None, None, Some(rows[1].key), Some(rows[2].key)]);
}

fn with_files(life: &Life, files: &[(&str, usize)]) {
    let files = files.iter().map(|(media_type, size)| NewFile {
        bytes: vec![b'x'; *size],
        media_type: (*media_type).into(),
    });
    let message = Message {
        client_id: "files".into(),
        text: "@Api look".into(),
        re: None,
        files: files.collect(),
    };
    life.ask(|groups| groups.send(ID, message)).unwrap();
}

#[test]
fn a_member_is_given_the_files_of_what_it_is_asked_and_told_where_they_are() {
    let life = Life::group_of(&["Api"]);
    let big = 2 * vendetta_protocol::rpc::group_chats::GROUP_PIECE + 7;
    with_files(&life, &[("image/png", 5), ("application/pdf", big)]);
    let prompt = life.asked("Api", 1);
    let paths = ["/files/5.png".to_owned(), format!("/files/{}.pdf", 5 + big)];
    let world = life.shared.0.lock().unwrap();
    let (_, turn) = (world.calls.iter())
        .find(|(method, _)| *method == "group_turn")
        .unwrap();
    assert_eq!(turn["files"], serde_json::json!(paths));
    assert!(paths.iter().all(|path| prompt.contains(path)), "{prompt}");
    assert_eq!(world.count("group_file"), 4);
    assert_eq!(world.staged.len(), 5 + big);
}

#[test]
fn a_member_that_takes_no_files_is_told_how_many_there_were() {
    let life = Life::of(&["Api"]);
    let sandbox = Some("shop".to_owned());
    (life.shared.0.lock().unwrap().agents)
        .get_mut(&key("Api"))
        .unwrap()
        .sandbox = sandbox;
    life.create(&["Api"]).unwrap();
    life.until(|world| world.agents[&key("Api")].member.is_some());
    with_files(&life, &[("image/png", 5), ("image/png", 6)]);
    assert!(life.asked("Api", 1).contains("2 files"));
    let world = life.shared.0.lock().unwrap();
    assert_eq!(world.count("group_file"), 1);
}

#[test]
fn files_arrive_after_a_call_that_failed_and_none_twice() {
    for (refused, files) in [
        // The first is given again, as nobody knows where it is.
        (("group_file", "no answer in time"), 3),
        (("group_turn", "too many calls wait for an answer"), 2),
        // They were swept meanwhile.
        (("group_turn", "group_files: not here"), 4),
    ] {
        let life = Life::group_of(&["Api"]);
        life.shared.0.lock().unwrap().refuse = Some(refused);
        with_files(&life, &[("image/png", 5), ("image/png", 6)]);
        let prompt = life.asked("Api", 1);
        assert_eq!(
            prompt.matches("/files/").count(),
            2,
            "{refused:?}: {prompt}"
        );
        let world = life.shared.0.lock().unwrap();
        assert_eq!(world.count("group_file"), files, "{refused:?}");
    }
}
