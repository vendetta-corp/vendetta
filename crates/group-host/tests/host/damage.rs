//! Files and a log that can't be read or written, and what is written where.

use crate::world::{ID, Life};
use vendetta_group_host::Error;
use vendetta_protocol::rpc::group_chats::{AskIs, HARNESS, OutOfUse};

#[test]
fn a_damaged_or_newer_file_puts_out_its_group_alone_and_stays_as_it_is() {
    for (text, why) in [
        ("{\"version\":1,", OutOfUse::Damaged),
        ("{\"version\":99,\"id\":7}", OutOfUse::Newer),
    ] {
        let mut life = Life::group_of(&["Api"]);
        let other = "00000000000000bb";
        let group = life.ask(|groups| groups.create(other, "Other", &[crate::world::agent("Api")]));
        group.unwrap();
        life.dies();
        std::fs::write(life.file(), text).unwrap();
        life.lives();
        let group = life.until_group(|group| group.title == "Release");
        assert_eq!(group.out_of_use, Some(why));
        assert_eq!(life.try_send("one", "text"), Err(Error::Unusable));
        assert_eq!(std::fs::read_to_string(life.file()).unwrap(), text);
        life.ask(|groups| groups.rename(other, None, "Still here"))
            .unwrap();
        life.ask(|groups| groups.delete(ID)).unwrap();
        assert!(!life.file().exists());
        assert_eq!(life.groups.list().unwrap().groups.len(), 1);
    }
}

#[test]
fn a_log_that_is_not_open_puts_all_out_until_it_is() {
    let mut life = Life::group_of(&["Api"]);
    life.send("@Api go");
    life.asked("Api", 1);
    life.shared.0.lock().unwrap().log = None;
    // The reply comes just then, and stays with its member.
    life.replies("Api", "Kept.");
    life.until_group(|group| group.out_of_use == Some(OutOfUse::Log));
    assert_eq!(life.try_send("one", "text"), Err(Error::Unusable));
    assert_eq!(life.ask(|groups| groups.delete(ID)), Err(Error::Unusable));
    life.opens_log(0);
    let group = life.until_group(|group| group.asks[0].state == AskIs::Answered);
    assert_eq!(group.out_of_use, None);

    // One that lacks what the group's file tells of is another log.
    life.dies();
    std::fs::rename(
        life.folder.path().join("log"),
        life.folder.path().join("lost"),
    )
    .unwrap();
    life.lives();
    life.until_group(|group| group.out_of_use == Some(OutOfUse::Log));
    assert_eq!(life.try_send("two", "text"), Err(Error::Unusable));
    life.ask(|groups| groups.delete(ID)).unwrap();
}

#[test]
fn on_a_full_disk_a_message_is_refused_and_a_reply_comes_later() {
    let life = Life::group_of(&["Api"]);
    life.try_send("one", "@Api go").unwrap();
    life.asked("Api", 1);
    life.until_group(|group| group.asks[0].state == AskIs::Given);
    life.opens_log(u64::MAX / 4);
    assert_eq!(life.try_send("two", "@Api more"), Err(Error::NoRoom));
    let again = life.try_send("one", "@Api go");
    assert!(again.is_ok(), "that one is there already");
    life.replies("Api", "Late.");
    life.until(|world| world.count("group_read") > 3);
    assert_eq!(life.words(), ["@Api go"]);
    life.opens_log(0);
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    assert_eq!(life.words(), ["@Api go", "Late."]);
}

#[test]
fn a_file_that_outlived_the_deletion_of_its_rows_goes_at_the_start() {
    let mut life = Life::group_of(&["Api"]);
    let file = std::fs::read(life.file()).unwrap();
    life.ask(|groups| groups.delete(ID)).unwrap();
    life.dies();
    std::fs::write(life.file(), file).unwrap();
    life.lives();
    life.until(|world| world.count("group_kept") > 1);
    let file = life.file();
    while file.exists() {
        std::thread::yield_now();
    }
    assert!(life.groups.list().unwrap().groups.is_empty());
}

#[test]
fn a_group_whose_rows_went_away_under_it_goes_by_itself() {
    let life = Life::group_of(&["Api"]);
    life.send("Before.");
    let log = life.shared.0.lock().unwrap().log.clone().unwrap();
    log.lock()
        .unwrap()
        .delete_conversation(HARNESS, ID)
        .unwrap();
    assert_eq!(life.try_send("one", "text"), Err(Error::Failed));
    goes(&life);
}

#[test]
fn a_deletion_that_failed_halfway_is_ended_at_the_next_look() {
    let life = Life::group_of(&["Api"]);
    life.send("Before.");
    // Nothing that the log could remove, so that it fails once the rows are gone.
    let stays = life.folder.path().join("log/files/stays");
    std::fs::create_dir(stays).unwrap();
    assert_eq!(life.ask(|groups| groups.delete(ID)), Err(Error::Failed));
    goes(&life);
    assert_eq!(life.ask(|groups| groups.delete(ID)), Ok(()));
}

/// Waits until the group and its file are gone, and its member was told.
fn goes(life: &Life) {
    life.until(|world| world.agents.values().all(|agent| agent.member.is_none()));
    assert!(!life.file().exists());
    assert!(life.groups.list().unwrap().groups.is_empty());
}

#[test]
fn no_words_are_anywhere_but_in_the_log() {
    let life = Life::group_of(&["Api"]);
    life.send("@Api sesame");
    life.asked("Api", 1);
    life.replies("Api", "sesame too");
    life.until_group(|group| group.asks[0].state == AskIs::Answered);
    let file = std::fs::read_to_string(life.file()).unwrap();
    let shown = format!("{:?} {:?}", life.group(), life.alerts());
    assert!(!file.contains("sesame") && !shown.contains("sesame"));
    let mode = std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(life.file()).unwrap());
    assert_eq!(mode & 0o777, 0o600);
}
