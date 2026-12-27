//! Which chat a conversation link opens, wherever it was written and wherever
//! this app is.
use super::*;
use vendetta_protocol::reference::{conversation_hash, key_hash, link, place_hash};

const ARCH: &str = "00112233aabbccdd";
const OTHER: &str = "57d7de7dc0f986f4";

fn own() -> String {
    vendetta_protocol::serialized_key("conversation", &["claude", "session"])
}

fn boxed() -> String {
    vendetta_protocol::sandbox_key("shop", &own()).unwrap()
}

fn on(worker: &str, key: &str) -> String {
    vendetta_protocol::worker_key(worker, key).unwrap()
}

fn bound(topic: &str, key: &str) -> BoundChat {
    BoundChat {
        topic: topic.to_owned(),
        conversation_key: key.to_owned(),
        ..Default::default()
    }
}

/// An app whose chats are of the conversations `keys`, with a chat to read
/// links in: what each of `links` in one of its messages opens.
fn opened(worker: Option<&str>, keys: &[&str], hashes: &[String]) -> Vec<Option<usize>> {
    let (_directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let reader = chat("✓ shop / CEO");
    let chats: Vec<String> = keys.iter().map(|_| chat("✓ shop / CTO")).collect();
    let mut state = hub.lock();
    state.set_worker_id(worker.map(str::to_owned));
    state.set_chats(
        chats
            .iter()
            .zip(keys)
            .map(|(chat, key)| bound(chat, key))
            .collect(),
    );
    let mut message = wire::Message::new(
        "1".into(),
        Some(reader),
        wire::Sender::Agent,
        1,
        wire::Kind::Text,
        String::new(),
    );
    message.refs = hashes
        .iter()
        .map(|hash| wire::Ref {
            link: link(hash, None),
            topic: None,
            anchor: None,
        })
        .collect();
    state.link_refs(&mut message);
    message
        .refs
        .iter()
        .map(|reference| {
            let topic = reference.topic.as_ref()?;
            Some(chats.iter().position(|chat| chat == topic).unwrap())
        })
        .collect()
}

/// Links as each place that sees the conversation writes them now, and as
/// it wrote them before links read the same everywhere.
fn written(keys: &[&str]) -> Vec<String> {
    keys.iter()
        .flat_map(|key| [conversation_hash(key), key_hash(key)])
        .collect()
}

#[test]
fn a_sandboxs_link_opens_on_its_host_and_from_every_other_place() {
    let (own, boxed) = (own(), boxed());
    let fleet = on(ARCH, &boxed);
    let links = written(&[&own, &boxed, &fleet]);
    // On the host, on the coordinator, and on another worker.
    for (worker, key) in [(Some(ARCH), &boxed), (Some(OTHER), &fleet), (None, &fleet)] {
        assert_eq!(opened(worker, &[key], &links), [Some(0); 6], "{key}");
    }
    // A host that knows no coordinator: all but the coordinator's old link.
    let alone = opened(None, &[&boxed], &links);
    assert_eq!(alone[..5], [Some(0); 5]);
    assert_eq!(alone[5], None);
}

#[test]
fn a_hosts_own_agents_link_opens_on_the_coordinator_and_other_workers() {
    let own = own();
    let fleet = on(ARCH, &own);
    let links = written(&[&own, &fleet]);
    for (worker, key) in [(Some(ARCH), &own), (Some(OTHER), &fleet), (None, &fleet)] {
        assert_eq!(opened(worker, &[key], &links), [Some(0); 4], "{key}");
    }
}

#[test]
fn a_shared_agents_links_open_for_the_person_it_is_shared_with() {
    let boxed = boxed();
    let theirs = vendetta_protocol::peer_key("georgi", &boxed).unwrap();
    let links = written(&[&own(), &boxed, &theirs]);
    assert_eq!(opened(None, &[&theirs], &links), [Some(0); 6]);
}

#[test]
fn a_link_to_a_conversation_not_listed_here_opens_nothing() {
    let private = vendetta_protocol::serialized_key("conversation", &["claude", "private"]);
    let same_session = vendetta_protocol::serialized_key("conversation", &["codex", "session"]);
    let links = written(&[&private, &same_session]);
    assert_eq!(opened(Some(ARCH), &[&boxed()], &links), [None; 4]);
}

/// A session held at two places, as after a move, keeps a chat of each: a
/// link opens the live one, and team places and senders stay with their own.
#[test]
fn of_two_chats_of_one_session_the_live_one_opens() {
    let (_directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let (ended, live) = (chat("■ shop / CTO"), chat("▶ shop / CTO"));
    let mut state = hub.lock();
    state.set_chats(vec![bound(&ended, &own()), bound(&live, &boxed())]);
    let hash = conversation_hash(&own());
    assert_eq!(state.linked_chat(&hash, Some(&ended)), Some(&live));
    let sender = |key: &str| {
        let origin = crate::PromptOrigin {
            kind: wire::OriginKind::Agent,
            name: None,
            conversation_key: Some(key.to_owned()),
            via: None,
        };
        state.wire_origin(&origin).topic
    };
    assert_eq!(sender(&own()), Some(ended.clone()));
    assert_eq!(sender(&boxed()), Some(live.clone()));
    let shown = |chat: &str| state.wire_topic(state.topic(chat).unwrap());
    assert_eq!(shown(&ended).conversation, shown(&live).conversation);
    assert_ne!(shown(&ended).fleet_key, shown(&live).fleet_key);
}

/// A prompt's sender is named by its key as its own place has it: found however
/// it is wrapped here, and never as its session's copy in another place.
#[test]
fn a_prompts_sender_is_never_its_sessions_copy() {
    let (_directory, hub, mut app) = hub();
    let chat = app.create("✓ shop / CTO", None).unwrap().thread.unwrap();
    let mut state = hub.lock();
    let mut sender = |listed: &str, key: &str| {
        state.set_chats(vec![bound(&chat, listed)]);
        let origin = crate::PromptOrigin {
            kind: wire::OriginKind::Agent,
            name: None,
            conversation_key: Some(key.to_owned()),
            via: None,
        };
        state.wire_origin(&origin).topic.is_some()
    };
    // Another worker's agent, as that worker lists it.
    assert!(sender(&on(OTHER, &own()), &own()));
    assert!(sender(&on(OTHER, &boxed()), &boxed()));
    // The sandbox's sender gone, the host's copy is not it, nor the other way
    // round, on this worker or another.
    assert!(!sender(&own(), &boxed()));
    assert!(!sender(&boxed(), &own()));
    assert!(!sender(&on(OTHER, &boxed()), &own()));
}

/// Before the first status read this worker may be joined: a mention of another
/// worker's copy opens nothing here then, as after it.
#[test]
fn a_mention_of_a_copy_elsewhere_opens_nothing_before_the_workers_id_is_read() {
    let (_directory, hub, mut app) = hub();
    let mut chat = || app.create("✓ shop / CTO", None).unwrap().thread.unwrap();
    let (reader, host) = (chat(), chat());
    let mut state = hub.lock();
    state.set_chats(vec![bound(&host, &own())]);
    let name = link(&place_hash(&own(), Some(OTHER)), None);
    let text = format!(
        "ask @CTO\n\nVendetta references:\n- @CTO: Vendetta agent, link {name}, conversation_key {}",
        own()
    );
    let mut message = wire::Message::new(
        "1".into(),
        Some(reader),
        wire::Sender::Owner,
        1,
        wire::Kind::Text,
        text,
    );
    crate::app_wire::derive(&mut message);
    for read in [false, true] {
        if read {
            state.set_worker_id(Some(ARCH.to_owned()));
        }
        state.link_refs(&mut message);
        assert_eq!(message.refs.len(), 1);
        assert_eq!(message.refs[0].topic, None, "{read}");
    }
}

/// A mention's link has its agent's `fleet_key` when it was sent. It opens that
/// very agent's chat, never the copy's, though the worker joined a coordinator
/// or left it since.
#[test]
fn a_mention_opens_its_own_copy_after_joining_and_leaving() {
    let (_directory, hub, mut app) = hub();
    let mut chat = || app.create("✓ shop / CTO", None).unwrap().thread.unwrap();
    let (reader, host, inside) = (chat(), chat(), chat());
    let mut state = hub.lock();
    state.set_chats(vec![bound(&host, &own()), bound(&inside, &boxed())]);
    for (then, now) in [
        (None, None),
        (None, Some(ARCH)),
        (Some(ARCH), Some(ARCH)),
        (Some(ARCH), None),
    ] {
        for (key, chat) in [(own(), &host), (boxed(), &inside)] {
            state.set_worker_id(then.map(str::to_owned));
            let name = link(&state.topic_fleet_key(chat).unwrap(), None);
            let text = format!(
                "ask @CTO\n\nVendetta references:\n- @CTO: Vendetta agent, link {name}, conversation_key {key}"
            );
            let mut message = wire::Message::new(
                "1".into(),
                Some(reader.clone()),
                wire::Sender::Owner,
                1,
                wire::Kind::Text,
                text,
            );
            state.set_worker_id(now.map(str::to_owned));
            crate::app_wire::derive(&mut message);
            state.link_refs(&mut message);
            let opens: Vec<_> = message.refs.iter().map(|r| (&r.link, &r.topic)).collect();
            assert_eq!(
                opens,
                [(&name, &Some(chat.clone()))],
                "{then:?} {now:?} {key}"
            );
        }
    }
}

/// A tapped alert names the agent it is about ([`place_hash`]): its own chat
/// opens, though it ended and its session's copy in a sandbox or on another
/// worker still runs, with this worker joined to a coordinator or not.
#[test]
fn a_tapped_alert_opens_its_own_agents_chat_past_a_live_copy() {
    let (_directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let chats = [
        chat("■ shop / CTO"),
        chat("▶ shop / CTO"),
        chat("▶ shop / CTO"),
    ];
    let mut state = hub.lock();
    for joined in [None, Some(ARCH)] {
        state.set_worker_id(joined.map(str::to_owned));
        state.set_chats(vec![
            bound(&chats[0], &own()),
            bound(&chats[1], &boxed()),
            bound(&chats[2], &on(OTHER, &own())),
        ]);
        let alerts = [
            place_hash(&own(), joined),
            place_hash(&boxed(), joined),
            place_hash(&own(), Some(OTHER)),
        ];
        for (chat, alert) in chats.iter().zip(&alerts) {
            assert_eq!(state.linked_chat(alert, None), Some(chat), "{joined:?}");
        }
        // One from before it joined still does.
        let before = place_hash(&own(), None);
        assert_eq!(state.linked_chat(&before, None), Some(&chats[0]));
    }
}

/// A chat's `fleet_key` is its place's name as this worker's id stands: kept
/// while the id is not read, as when the app starts, and taken again when it is
/// read to have changed, or to be none.
#[test]
fn a_chats_fleet_key_follows_its_worker_as_it_joins_leaves_and_joins_again() {
    let (directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let chats = [
        chat("▶ shop / CTO"),
        chat("▶ shop / CTO"),
        chat("▶ shop / CTO"),
    ];
    let keys = [own(), boxed(), on(OTHER, &own())];
    let bind = |state: &mut State| {
        let all = chats.iter().zip(&keys);
        state.set_chats(all.map(|(chat, key)| bound(chat, key)).collect());
    };
    let named = |state: &State| {
        chats.each_ref().map(|chat| {
            state
                .wire_topic(state.topic(chat).unwrap())
                .fleet_key
                .unwrap()
        })
    };
    let names = |own: Option<&str>| keys.each_ref().map(|key| place_hash(key, own));
    bind(&mut hub.lock());
    let again = "0f1e2d3c4b5a6978";
    for joined in [None, Some(ARCH), None, Some(again), None] {
        let mut state = hub.lock();
        state.set_worker_id(joined.map(str::to_owned));
        assert_eq!(named(&state), names(joined), "{joined:?}");
        drop(state);
        // The app started again, before it reads the id.
        let restarted = Hub::open(directory.path().to_path_buf()).unwrap();
        let mut state = restarted.lock();
        assert_eq!(named(&state), names(joined), "{joined:?} unbound");
        bind(&mut state);
        assert_eq!(named(&state), names(joined), "{joined:?} unread");
        // It left while the app was down.
        state.set_worker_id(None);
        assert_eq!(named(&state), names(None), "{joined:?} left");
        drop(state);
        drop(restarted);
        // This test's own app saves what it holds again.
        hub.lock().save().unwrap();
    }
}

/// Two chats of one session on `ARCH`, the host's and its sandbox's, and the
/// Master's, on an app that knows the workers `known`.
fn copies(known: &[&str]) -> (tempfile::TempDir, Arc<Hub>, [String; 3]) {
    let (directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let chats = [
        chat("▶ shop / CTO"),
        chat("■ shop / CTO"),
        chat("▶ shop / CEO"),
    ];
    let master = vendetta_protocol::serialized_key("conversation", &["claude", "master"]);
    let mut state = hub.lock();
    let ids: Vec<String> = known.iter().map(|id| (*id).to_owned()).collect();
    state.set_worker_names(ids.clone(), ids);
    state.set_chats(vec![
        bound(&chats[0], &on(ARCH, &own())),
        BoundChat {
            sandbox: Some(wire::AgentSandbox {
                name: "shop".into(),
                state: wire::SandboxState::Running,
            }),
            ..bound(&chats[1], &on(ARCH, &boxed()))
        },
        BoundChat {
            master: true,
            ..bound(&chats[2], &on(OTHER, &master))
        },
    ]);
    drop(state);
    (directory, hub, chats)
}

#[test]
fn a_removed_workers_chat_is_opened_by_no_link() {
    let hash = conversation_hash(&own());
    let (_directory, hub, _) = copies(&[OTHER]);
    assert_eq!(hub.lock().linked_chat(&hash, None), None);
    // One listed copy opens, though the removed worker's still reads live.
    let (_directory, hub, [live, ended, _]) = copies(&[OTHER, ARCH]);
    let mut state = hub.lock();
    assert_eq!(state.linked_chat(&hash, None), Some(&live));
    state.set_chats(vec![
        bound(&live, &on(ARCH, &own())),
        bound(&ended, &on(OTHER, &boxed())),
    ]);
    state.set_worker_names(vec![OTHER.into()], vec![OTHER.into()]);
    assert_eq!(state.linked_chat(&hash, None), Some(&ended));
    // Nor is a deleted chat.
    state.persisted.topics.get_mut(&ended).unwrap().deleted = true;
    assert_eq!(state.linked_chat(&hash, None), None);
}

#[test]
fn a_member_shows_under_its_own_manager_never_the_managers_copy() {
    let (_directory, hub, [host, boxed_chat, member]) = copies(&[ARCH, OTHER]);
    let mut state = hub.lock();
    let mut managed = |managers: &[String], chats: &[(&str, String)]| {
        let mut bound: Vec<BoundChat> = chats.iter().map(|(chat, key)| bound(chat, key)).collect();
        bound.push(BoundChat {
            managers: managers.to_vec(),
            ..self::bound(&member, "member")
        });
        state.set_chats(bound);
        state.wire_topic(state.topic(&member).unwrap()).managers
    };
    let both = [(&*host, own()), (&*boxed_chat, boxed())];
    assert_eq!(managed(&[own()], &both), std::slice::from_ref(&host));
    assert_eq!(
        managed(&[boxed()], &both),
        std::slice::from_ref(&boxed_chat)
    );
    assert!(managed(&[boxed()], &both[..1]).is_empty());
}

/// The Master acts on whom the owner looks at: one of two copies is named
/// apart, by its `fleet_key` and by its place.
#[test]
fn looking_at_a_copy_names_that_copy_to_the_master() {
    let (_directory, hub, [_, boxed_chat, _]) = copies(&[ARCH, OTHER]);
    let mut state = hub.lock();
    let mut marker = |looking_at: String| {
        state.set_command(1, true, Some(looking_at));
        state.command_marker(1, None).unwrap()
    };
    let told = |hash: String, place: &str| {
        format!(
            " Looking at \"CTO\" ({}), the copy {place}.]",
            link(&hash, None)
        )
    };
    let (host_key, boxed_key) = (on(ARCH, &own()), on(ARCH, &boxed()));
    let said = marker(key_hash(&host_key));
    assert!(
        said.ends_with(&told(
            key_hash(&host_key),
            &format!("in no sandbox on worker \"{ARCH}\"")
        )),
        "{said}"
    );
    let said = marker(key_hash(&boxed_key));
    assert!(
        said.ends_with(&told(
            key_hash(&boxed_key),
            &format!("in sandbox \"shop\" on worker \"{ARCH}\"")
        )),
        "{said}"
    );
    // With one chat of the session, the link every place writes.
    state.set_chats(vec![bound(&boxed_chat, &boxed_key)]);
    let said = state.command_marker(1, None).unwrap();
    let plain = format!("({}).]", link(&conversation_hash(&own()), None));
    assert!(said.ends_with(&plain), "{said}");
}

/// A link made before the agent had a session opens the chat whose
/// conversation it became, in its sandbox and elsewhere, and never the chat
/// its process goes on in after `/clear`.
#[test]
fn a_link_from_before_the_session_opens_the_chat_it_became() {
    let process = vendetta_protocol::process_key("boot", "claude", 7, "11");
    let next = vendetta_protocol::serialized_key("conversation", &["claude", "next"]);
    let early = conversation_hash(&process);
    let (_directory, hub, mut app) = hub();
    let group = app.create_group("shop", "shop").unwrap();
    let mut chat = |name: &str| app.create(name, Some(&group)).unwrap().thread.unwrap();
    let chats = [chat("\u{25b6} shop / CTO"), chat("\u{25b6} shop / CEO")];
    let mut state = hub.lock();
    let sandboxed = |key: &str| vendetta_protocol::sandbox_key("shop", key).unwrap();
    let as_is = |key: &str| key.to_owned();
    let places: [&dyn Fn(&str) -> String; 2] = [&as_is, &sandboxed];
    for place in places {
        state.set_chats(vec![
            BoundChat {
                early_keys: vec![place(&process)],
                ..bound(&chats[0], &place(&own()))
            },
            bound(&chats[1], &place(&next)),
        ]);
        assert_eq!(state.linked_chat(&early, None), Some(&chats[0]));
        let named = conversation_hash(&next);
        assert_eq!(state.linked_chat(&named, None), Some(&chats[1]));
        // Without a session again, its key names neither.
        state.set_chats(vec![BoundChat {
            process_key_spent: true,
            ..bound(&chats[1], &place(&process))
        }]);
        assert_eq!(state.linked_chat(&early, None), None);
    }
}
