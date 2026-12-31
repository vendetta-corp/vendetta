//! What the owner asks of their groups.

use crate::world::{Agent, ID, Life, agent, key};
use vendetta_group_host::Error;
use vendetta_groups::NoMember;
use vendetta_protocol::rpc::group_chats::{AskEnd, AskIs, GroupAsk};

#[test]
fn a_group_is_made_once_however_often_it_is_asked_for() {
    let life = Life::group_of(&["Api", "Web"]);
    let group = life.create(&["Api", "Web"]).unwrap();
    assert_eq!(group.title, "Release");
    let names: Vec<_> = group
        .members
        .iter()
        .map(|one| (one.no, &*one.name))
        .collect();
    assert_eq!(names, [(1, "Api"), (2, "Web")]);
    assert_eq!(life.groups.list().unwrap().groups.len(), 1);
}

#[test]
fn nothing_is_made_when_an_agent_cant_be_a_member_or_works_elsewhere() {
    let life = Life::of(&["Api", "Web", "Box"]);
    let set = |name: &str, change: fn(&mut Agent)| {
        let mut world = life.shared.0.lock().unwrap();
        change(world.agents.get_mut(name).unwrap());
    };
    set(&key("Web"), |agent| agent.no_member = Some("shared"));
    set(&key("Box"), |agent| agent.sandbox = Some("box".into()));
    assert_eq!(
        life.create(&["Api", "Web"]).unwrap_err(),
        Error::NoMember(key("Web"), NoMember::Shared)
    );
    assert_eq!(life.create(&["Api", "Box"]).unwrap_err(), Error::OtherPlace);
    assert_eq!(life.create(&["Api", "Api"]).unwrap_err(), Error::AlreadyIn);
    assert!(matches!(
        life.create(&["Api", "None"]),
        Err(Error::Unreachable(_))
    ));
    for (said, why) in [
        ("group_off: off", Error::Off(key("Api"))),
        ("Unknown method group_member", Error::Older(key("Api"))),
    ] {
        life.shared.0.lock().unwrap().refuse = Some(("group_member", said));
        assert_eq!(life.create(&["Api"]).unwrap_err(), why);
    }
    assert!(life.groups.list().unwrap().groups.is_empty());
    assert!(!life.file().exists() && life.rows().is_empty());

    life.create(&["Box"]).unwrap();
    let added = life.ask(|groups| groups.add(ID, &agent("Api")));
    assert_eq!(added.unwrap_err(), Error::OtherPlace);
}

#[test]
fn members_come_and_go_and_names_change() {
    let life = Life::group_of(&["Api"]);
    life.shared
        .0
        .lock()
        .unwrap()
        .agents
        .insert(key("Web"), Agent::default());
    let group = life.ask(|groups| groups.add(ID, &agent("Web"))).unwrap();
    assert_eq!(group.members[1].name, "Web");
    let again = life.ask(|groups| groups.add(ID, &agent("Web")));
    assert_eq!(again.unwrap_err(), Error::AlreadyIn);
    let group = life
        .ask(|groups| groups.rename(ID, Some(2), "Page"))
        .unwrap();
    assert_eq!(group.members[1].name, "Page");
    let group = life.ask(|groups| groups.remove(ID, 2)).unwrap();
    assert!(group.members[1].left);
    life.until(|world| world.agents[&key("Web")].member.is_none());

    life.ask(|groups| groups.rename(ID, None, "Launch"))
        .unwrap();
    let log = life.shared.0.lock().unwrap().log.clone().unwrap();
    let chat = log.lock().unwrap().chat_of("group", ID).unwrap().unwrap();
    assert_eq!(chat.title.as_deref(), Some("Launch"));
}

#[test]
fn one_send_that_comes_twice_is_one_message() {
    let life = Life::group_of(&["Api"]);
    let n = life.try_send("same", "@Api go").unwrap();
    assert_eq!(life.try_send("same", "@Api go").unwrap(), n);
    life.asked("Api", 1);
    assert!(matches!(
        life.try_send("a b", "text"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        life.try_send("empty", " \n"),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        life.try_send("long", &"\n".repeat(24 * 1024)),
        Err(Error::Invalid("a message needs a text or a file"))
    );
    assert_eq!(
        life.try_send("long", &"a\n".repeat(24 * 1024)),
        Err(Error::TooLong)
    );
    assert_eq!(life.words().len(), 1);
}

#[test]
fn stop_ends_what_runs_and_nothing_it_said_asks_anybody() {
    let life = Life::group_of(&["Api", "Web"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.with_turn("Api", |turn| turn.reply = Some("@Web go on".into()));
    life.ask(|groups| groups.stop(ID, None)).unwrap();
    let group = life.until_group(|group| group.members.iter().all(|member| !member.busy));
    assert_eq!(life.words(), ["@Api go", "@Web go on"]);
    assert_eq!(group.asks.len(), 1);
    assert!(life.alerts().is_empty(), "they stopped it themselves");
}

#[test]
fn a_held_ask_is_told_once_and_goes_when_the_owner_lets_it() {
    let life = Life::group_of(&["Api", "Web"]);
    life.send("@Api go");
    // The two ask each other until the count holds them.
    for round in 0..7 {
        let (name, other) = [("Api", "Web"), ("Web", "Api")][round % 2];
        life.asked(name, round / 2 + 1);
        life.replies(name, &format!("@{other} go"));
        life.until_group(|group| group.asks.len() == round + 2);
    }
    let held = life.asks().pop().unwrap();
    assert_eq!((held.state, held.member), (AskIs::Held, 2));
    let waits = |alert: &String| alert.contains("waits for you");
    life.until(|world| world.alerts.iter().any(|alert| waits(&alert.text)));
    assert_eq!(life.alerts().iter().filter(|alert| waits(alert)).count(), 1);
    assert!(held.again);
    life.ask(|groups| groups.ask_again(ID, held.row, held.member))
        .unwrap();
    life.asked("Web", 4);
    life.until_group(|group| group.asks.last().unwrap().state == AskIs::Given);
    let cancelled = life.ask(|groups| groups.cancel_ask(ID, held.row, held.member));
    assert_eq!(cancelled.unwrap_err(), Error::NotNow);
}

#[test]
fn an_ask_that_waits_is_cancelled_alone() {
    let life = Life::group_of(&["Api"]);
    life.send("@Api one");
    life.asked("Api", 1);
    life.until_group(|group| group.asks[0].state == AskIs::Given);
    let two = life.send("@Api two");
    let group = life.ask(|groups| groups.cancel_ask(ID, two, 1)).unwrap();
    assert_eq!(group.asks[0].state, AskIs::Given);
    assert_eq!(
        (group.asks[1].state, group.asks[1].why),
        (AskIs::Cancelled, Some(AskEnd::Owner))
    );
}

#[test]
fn a_deleted_group_is_gone_for_good_also_for_a_worker_that_was_away() {
    let mut life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.shared.0.lock().unwrap().down = true;
    life.ask(|groups| groups.delete(ID)).unwrap();
    life.ask(|groups| groups.delete(ID)).unwrap();
    assert!(!life.file().exists() && life.rows().is_empty());
    assert_eq!(life.create(&["Api"]).unwrap_err(), Error::Deleted);
    assert!(
        life.shared.0.lock().unwrap().agents[&key("Api")]
            .member
            .is_some()
    );
    life.shared.0.lock().unwrap().down = false;
    life.until(|world| world.agents[&key("Api")].member.is_none());
    life.restarts();
    assert!(life.groups.list().unwrap().groups.is_empty());
}

#[test]
fn the_agents_of_a_computer_that_leaves_are_out_and_what_waits_for_them_is_over() {
    let mut life = Life::of(&["Api", "Web"]);
    let web = |change: fn(&mut Agent)| {
        change(
            life.shared
                .0
                .lock()
                .unwrap()
                .agents
                .get_mut(&key("Web"))
                .unwrap(),
        );
    };
    web(|agent| agent.line = "other".into());
    life.create(&["Api", "Web"]).unwrap();
    life.until(|world| world.agents.values().all(|agent| agent.member.is_some()));
    life.send("@Api @Web How far?");
    life.asked("Web", 1);
    let next = life.send("@Web And now?");

    // Its log is not open just then: they are out once it is.
    life.dies();
    life.shared.0.lock().unwrap().left.insert("other".into());
    life.lives();
    let group = life.until_group(|group| group.members[1].left);
    assert!(!group.members[0].left);
    let of_web = |ask: &&GroupAsk| (ask.row, ask.member) == (next, 2);
    let of_web = group.asks.iter().find(of_web).unwrap();
    assert_eq!(
        (of_web.state, of_web.why),
        (AskIs::Cancelled, Some(AskEnd::Left))
    );
    life.asked("Api", 1);
}

#[test]
fn an_agent_on_a_host_vendetta_made_is_in_no_group_with_others() {
    let life = Life::of(&["Api", "Far"]);
    let far = |line: &str| {
        let mut world = life.shared.0.lock().unwrap();
        world.agents.get_mut(&key("Far")).unwrap().line = line.into();
    };
    far("made");
    assert_eq!(life.create(&["Api", "Far"]).unwrap_err(), Error::OtherPlace);
    life.create(&["Far"]).unwrap();
    // Another made host is another place too, and an own computer the same one.
    far("made-2");
    let added = life.ask(|groups| groups.add(ID, &agent("Api")));
    assert_eq!(added.unwrap_err(), Error::OtherPlace);
}

#[test]
fn a_host_vendetta_made_hears_of_no_group_but_its_own_agents() {
    let life = Life::group_of(&["Api"]);
    let kept = |line: &str| {
        life.groups.connected(line);
        life.until(|world| {
            let mut asked = world.calls.iter().zip(&world.asked_at);
            asked.any(|((method, _), at)| *method == "group_kept" && at == line)
        });
        let world = life.shared.0.lock().unwrap();
        let mut asked = world.calls.iter().zip(&world.asked_at);
        let told = asked.find(|((method, _), at)| *method == "group_kept" && *at == line);
        told.unwrap().0.1["groups"].clone()
    };
    assert_eq!(kept("made"), serde_json::json!([]));
    assert_eq!(kept("another"), serde_json::json!([ID]));
}

#[test]
fn a_muted_group_tells_the_owner_nothing_until_it_is_muted_no_more() {
    let mut life = Life::group_of(&["Api", "Web"]);
    let muted = |life: &Life, muted| life.ask(|groups| groups.mute(ID, muted)).unwrap().muted;
    assert!(muted(&life, true));
    life.restarts();
    life.until_group(|group| group.out_of_use.is_none());
    assert!(life.group().muted, "it is the group's own");
    // A reply to the owner, asks up to one that is held, and the last reply of all.
    life.send("@Api go");
    for round in 0..7 {
        let (name, other) = [("Api", "Web"), ("Web", "Api")][round % 2];
        life.asked(name, round / 2 + 1);
        life.replies(name, &format!("@{other} @owner go"));
        life.until_group(|group| group.asks.len() == round + 2);
    }
    assert_eq!(life.asks().pop().unwrap().state, AskIs::Held);
    life.until_nothing_waits();
    assert!(life.alerts().is_empty(), "{:?}", life.alerts());
    // What came meanwhile is not told later.
    assert!(!muted(&life, false));
    life.send("@Api and now?");
    life.asked("Api", 5);
    life.replies("Api", "Now it is.");
    life.until(|world| !world.alerts.is_empty());
    assert_eq!(life.alerts(), ["Api replied to you."]);
}
