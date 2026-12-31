//! What is asked of the members, when, and what comes back of it.

use crate::world::Life;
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
    assert!(world.agents["test:Web"].turns.is_empty(), "nobody asked it");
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
    life.until_group(|group| group.members.iter().all(|member| !member.busy));
    assert!(!life.groups.waits());
    let before = life.calls();
    for state in ["running", "idle"] {
        life.listed("Api", state);
        life.groups.grew(&["test:Api".into()]);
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
fn a_turn_is_read_when_its_agent_changes_and_not_while_it_writes() {
    let life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.until_group(|group| group.asks[0].state == AskIs::Given);
    life.listed("Api", "running");
    life.until(|world| world.count("group_read") == 1);
    life.groups.grew(&["test:Api".into()]);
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
    life.groups.gone(&["test:Api".into()]);
    let group = life.until_group(|group| group.members[0].left);
    assert!(!group.members[1].left);
    assert_eq!(life.words(), ["@Api go", "Said."]);
}
