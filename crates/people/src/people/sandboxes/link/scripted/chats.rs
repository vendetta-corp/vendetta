//! The copier of chats against scripted sandboxes: what it asks, and when it asks nothing.

use super::*;
use crate::people::sandboxes::chats::Copier;
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_agents::agents::message_log::sandboxes::{Found, is_due};

const ASK: &str = "transcript_part";

/// An instance of its own, whose log these sandboxes' copies are in.
fn instance(name: &str) -> (tempfile::TempDir, Arc<vendetta_instance::Instance>) {
    vendetta_layers_testing::serve();
    let folder = tempfile::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new(name);
    instance.set_var("XDG_STATE_HOME", folder.path().join("state"));
    instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
    (folder, instance)
}

fn conversation(session: &str) -> String {
    vendetta_protocol::conversation_key("", "fixture", 1, "1", session)
}

fn process(pid: u32) -> String {
    vendetta_protocol::process_key("boot", "fixture", pid, "1")
}

fn entry(session: &str, pid: u32) -> Value {
    json!({"conversation_key": conversation(session), "process_key": process(pid),
        "title": session, "updated_ms": pid, "exited": false})
}

fn listing(sessions: &[&str]) -> Answer {
    let entries = (1..)
        .zip(sessions)
        .map(|(pid, session)| entry(session, pid));
    Ok(json!({"entries": entries.collect::<Vec<_>>()}))
}

/// The whole of a transcript that says `text`, as a sandbox answers when nothing of it is here.
fn whole(text: &str) -> Value {
    let bytes = STANDARD.encode(text);
    json!({"size": text.len(), "head": bytes, "before": "", "data": bytes})
}

fn all_of(linked: &[(&str, &Linked)]) -> Links {
    let links = linked.iter();
    Links {
        links: Mutex::new(
            links
                .map(|(name, linked)| ((*name).to_owned(), linked.link.clone()))
                .collect(),
        ),
        publish: Box::new(|_| {}),
        config: None,
        chats: Default::default(),
    }
}

#[test]
fn a_sandbox_is_asked_only_for_what_changed() {
    let (_folder, instance) = instance("sandbox-chats-changed");
    let _entered = instance.enter();
    let linked = linked(&[
        ("list_history", listing(&["a", "b"])),
        (ASK, Ok(whole("one\n"))),
    ]);
    running(&linked);
    let links = all_of(&[("m", &linked)]);
    let mut copier = Copier::new(|| {});
    assert!(!copier.pass(&links));
    let asked = || linked.sandbox.asked(ASK);
    // The newest first.
    let first = ["b", "a"].map(|name| json!({"conversation_key": conversation(name), "from": 0}));
    assert_eq!(asked(), first);
    assert!(!copier.pass(&links) && !copier.pass(&links));
    assert_eq!(asked().len(), 2, "nothing changed");

    // One grew: it alone is asked for, from where its copy ends.
    let process_key = vendetta_protocol::sandbox_key("m", &process(1)).unwrap();
    links.chats.events(&[Event::Transcript { process_key }]);
    linked.sandbox.answer(
        ASK,
        Ok(json!({"size": 8, "head": STANDARD.encode("one\ntwo\n"),
            "before": STANDARD.encode("one\n"), "data": STANDARD.encode("two\n")})),
    );
    assert!(!copier.pass(&links));
    assert_eq!(asked().len(), 3);
    assert_eq!(
        asked()[2],
        json!({"conversation_key": conversation("a"), "from": 4})
    );
    copier.pass(&links);
    assert_eq!(asked().len(), 3);
}

/// What the sandbox lists no more is asked for by key, once a link, if the app has it.
#[test]
fn an_older_chat_the_app_lists_is_copied_by_its_key() {
    let (_folder, instance) = instance("sandbox-chats-older");
    let _entered = instance.enter();
    let linked = linked(&[("list_history", listing(&["a"])), (ASK, Ok(whole("one\n")))]);
    running(&linked);
    let links = all_of(&[("m", &linked)]);
    let mut copier = Copier::new(|| {}).with_app(std::rc::Rc::new(|| {
        let older = conversation("old");
        let own = |name| vendetta_protocol::sandbox_key(name, &older);
        Some([own("m")?, own("another")?, older.clone()].into())
    }));
    linked.sandbox.answer("list_history", listing(&["old"]));
    let listed = linked.sandbox.asked("list_history").len();
    copier.pass(&links);
    let named = |at: usize| linked.sandbox.asked("list_history")[at..].to_vec();
    let by_key = json!({"conversation_keys": [conversation("old")]});
    assert_eq!(named(listed), [by_key]);
    let asked = linked.sandbox.asked(ASK);
    let keys: Vec<_> = asked
        .iter()
        .map(|asked| &asked["conversation_key"])
        .collect();
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(keys.contains(&&json!(conversation("old"))));
    copier.pass(&links);
    assert_eq!(linked.sandbox.asked("list_history").len(), listed + 1);
    assert_eq!(linked.sandbox.asked(ASK).len(), 2, "nothing changed");
}

/// Resumed, the sandbox lists it itself: what was answered by key no longer describes it.
#[test]
fn an_older_chat_that_is_resumed_is_copied_as_the_sandbox_lists_it() {
    let (_folder, instance) = instance("sandbox-chats-older-resumed");
    let _entered = instance.enter();
    let linked = linked(&[("list_history", listing(&["a"])), (ASK, Ok(whole("one\n")))]);
    running(&linked);
    let links = all_of(&[("m", &linked)]);
    let mut copier = Copier::new(|| {}).with_app(std::rc::Rc::new(|| {
        Some([vendetta_protocol::sandbox_key("m", &conversation("old"))?].into())
    }));
    let mut ended = entry("old", 7);
    ended["exited"] = json!(true);
    // An answer may name others: only what was asked for counts.
    let answer = json!({"entries": [ended, entry("other", 8)]});
    linked.sandbox.answer("list_history", Ok(answer));
    copier.pass(&links);
    let asked = || linked.sandbox.asked(ASK).len();
    assert_eq!(asked(), 2, "a and old");

    let mut resumed = entry("old", 9);
    resumed["title"] = json!("Renamed");
    let answer = json!({"entries": [entry("a", 1), resumed]});
    linked.sandbox.answer("list_history", Ok(answer));
    linked.link.refresh_now(&links);
    links.chats.events(&[Event::History]);
    let had = STANDARD.encode("one\n");
    let nothing_new = json!({"size": 4, "head": had, "before": had, "data": ""});
    linked.sandbox.answer(ASK, Ok(nothing_new));
    copier.pass(&links);
    assert_eq!(asked(), 3, "it runs again");
    for _ in 0..4 {
        copier.pass(&links);
    }
    assert_eq!(asked(), 3, "nothing new");
}

/// One that does not answer is not asked again each second, and holds up no copying meanwhile.
#[test]
fn older_chats_a_sandbox_does_not_answer_for_wait_alone() {
    let (_folder, instance) = instance("sandbox-chats-older-held");
    let _entered = instance.enter();
    let linked = linked(&[("list_history", listing(&["a"])), (ASK, Ok(whole("one\n")))]);
    running(&linked);
    let links = all_of(&[("m", &linked)]);
    let mut copier = Copier::new(|| {}).with_app(std::rc::Rc::new(|| {
        Some([vendetta_protocol::sandbox_key("m", &conversation("old"))?].into())
    }));
    linked.sandbox.answer("list_history", Err("no".into()));
    let listed = linked.sandbox.asked("list_history").len();
    copier.pass(&links);
    copier.pass(&links);
    assert_eq!(linked.sandbox.asked("list_history").len(), listed + 1);
    assert_eq!(linked.sandbox.asked(ASK).len(), 1, "its other chat is here");
}

#[test]
fn a_new_sandbox_of_a_removed_ones_name_is_not_asked_for_its_chats() {
    let (_folder, instance) = instance("sandbox-chats-again");
    let _entered = instance.enter();
    let linked = linked(&[("list_history", listing(&["a"])), (ASK, Ok(whole("one\n")))]);
    running(&linked);
    let links = all_of(&[("m", &linked)]);
    let mut copier = Copier::new(|| {});
    copier.pass(&links);
    assert_eq!(linked.sandbox.asked(ASK).len(), 1);

    let directory = &linked.link.sandbox.directory;
    crate::people::sandboxes::projects::unmade(directory).unwrap();
    linked.sandbox.answer("list_history", listing(&["a", "b"]));
    linked.link.refresh_now(&links);
    links.chats.events(&[Event::History]);
    copier.pass(&links);
    let asked = linked.sandbox.asked(ASK);
    assert_eq!(asked.len(), 2, "its own alone: {asked:?}");
    assert_eq!(asked[1]["conversation_key"], conversation("b"));
}

#[test]
fn a_sandbox_that_never_answers_holds_no_other_and_rests() {
    let (_folder, instance) = instance("sandbox-chats-held");
    instance.set_var("VENDETTA_TEST_SANDBOX_CHATS_PART_MS", "50");
    let _entered = instance.enter();
    let sessions = listing(&["a", "b", "c"]);
    let held = linked(&[("list_history", sessions.clone()), (ASK, Err(HELD.into()))]);
    let well = linked(&[("list_history", sessions), (ASK, Ok(whole("one\n")))]);
    running(&held);
    running(&well);
    let (first, second) = (all_of(&[("m", &held)]), all_of(&[("m", &well)]));
    let mut copier = Copier::new(|| {});
    assert!(!copier.pass(&first));
    assert_eq!(held.sandbox.asked(ASK).len(), 1, "its other chats wait too");
    copier.pass(&first);
    assert_eq!(held.sandbox.asked(ASK).len(), 1);
    assert!(!Copier::new(|| {}).pass(&second));
    assert_eq!(well.sandbox.asked(ASK).len(), 3);
}

#[test]
fn a_sandbox_that_always_has_more_leaves_the_next_its_turn() {
    let (_folder, instance) = instance("sandbox-chats-more");
    instance.set_var("VENDETTA_TEST_SANDBOX_CHATS_TURN_MS", "0");
    let _entered = instance.enter();
    let mut endless = whole("one\n");
    endless["size"] = json!(1_000_000);
    let linked = linked(&[("list_history", listing(&["a", "b"])), (ASK, Ok(endless))]);
    running(&linked);
    let more = Copier::new(|| {}).pass(&all_of(&[("m", &linked)]));
    assert!(more, "the rest of it is for its next turn");
    assert_eq!(linked.sandbox.asked(ASK).len(), 1);
}

#[test]
fn an_older_image_is_asked_once_and_a_chat_it_refuses_holds_no_other() {
    let (_folder, instance) = instance("sandbox-chats-refused");
    let _entered = instance.enter();
    let old = linked(&[
        ("list_history", listing(&["a", "b"])),
        (ASK, Err("Unknown method transcript_part".into())),
    ]);
    running(&old);
    let links = all_of(&[("m", &old)]);
    let mut copier = Copier::new(|| {});
    copier.pass(&links);
    copier.pass(&links);
    assert_eq!(old.sandbox.asked(ASK).len(), 1);

    let found = |session: &str| {
        let key = conversation(session);
        Found::new(("m", ""), &key, "m".into(), session, 1, true).unwrap()
    };
    assert!(is_due(&found("a")), "it waits for the next image");
    for answer in [
        Err("no".into()),
        Ok(json!({"size": 4, "data": "?"})),
        Ok(json!("no")),
    ] {
        let refusing = linked(&[("list_history", listing(&["a", "b"])), (ASK, answer)]);
        running(&refusing);
        let links = all_of(&[("m", &refusing)]);
        let mut copier = Copier::new(|| {});
        assert!(!copier.pass(&links));
        assert_eq!(refusing.sandbox.asked(ASK).len(), 2);
        copier.pass(&links);
        assert_eq!(refusing.sandbox.asked(ASK).len(), 2, "not until it changes");
    }
}

#[test]
fn an_attached_sandboxs_chats_are_its_own_hosts_to_keep() {
    let (_folder, instance) = instance("sandbox-chats-attached");
    let _entered = instance.enter();
    let attached = linked_as(
        &[("list_history", listing(&["a"])), (ASK, Ok(whole("one\n")))],
        true,
    );
    running(&attached);
    assert!(!Copier::new(|| {}).pass(&all_of(&[("m", &attached)])));
    assert!(attached.sandbox.asked(ASK).is_empty());
}
