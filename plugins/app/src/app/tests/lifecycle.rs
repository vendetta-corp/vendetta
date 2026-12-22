//! Snooze and Settle: what they save, what wakes and unsettles a chat, and
//! what settles on its own.
use super::*;
use crate::app::lifecycle::Away;

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

fn shown(hub: &Hub, topic: &str) -> (Option<i64>, Option<wire::Settled>) {
    let state = hub.lock();
    let wire = state.wire_topic(state.topic(topic).unwrap());
    (wire.snoozed_until_ms, wire.settled)
}

fn last_topic(hub: &Hub) -> Value {
    let state = hub.lock();
    let (_, event) = state.recorded().pop().unwrap();
    let event: Value = serde_json::from_str(&event).unwrap();
    assert_eq!(event["type"], "topic", "{event}");
    event["topic"].clone()
}

fn message(id: &str, topic: Option<&str>, from: Sender, text: &str) -> wire::Message {
    let mut message = wire::Message::new(
        id.into(),
        topic.map(str::to_owned),
        from,
        NOW + id.parse::<i64>().unwrap_or(0),
        Kind::Text,
        text.into(),
    );
    if from == Sender::Agent {
        message.format = TextFormat::Markdown;
    }
    message
}

fn sweep(hub: &Hub, now: i64) {
    hub.lock().lifecycle_sweep(now);
}

#[test]
fn a_snooze_is_saved_shown_and_bounded() {
    let (directory, hub, mut app) = hub();
    let id = topic(&mut app).thread.unwrap();
    hub.lock().snooze(&id, NOW + HOUR, NOW).unwrap();
    assert_eq!(last_topic(&hub)["snoozed_until_ms"], NOW + HOUR);
    // It is the owner's: a new server with the same files still has it.
    drop(app);
    let reopened = Hub::open(directory.path().to_path_buf()).unwrap();
    assert_eq!(shown(&reopened, &id).0, Some(NOW + HOUR));
    // Ahead, and for a year at most.
    assert!(hub.lock().snooze(&id, NOW, NOW).is_err());
    assert!(hub.lock().snooze(&id, NOW + 400 * 24 * HOUR, NOW).is_err());
    assert!(hub.lock().snooze("t-none", NOW + HOUR, NOW).is_err());
    hub.lock().unsnooze(&id, NOW).unwrap();
    assert!(last_topic(&hub).get("snoozed_until_ms").is_none());
}

#[test]
fn a_chat_is_snoozed_or_settled_never_both_and_the_master_neither() {
    let (_directory, hub, mut app) = hub();
    let id = topic(&mut app).thread.unwrap();
    hub.lock()
        .settle(&id, wire::SettledWhy::Manual, NOW)
        .unwrap();
    assert_eq!(
        last_topic(&hub)["settled"],
        json!({"at_ms": NOW, "why": "manual"})
    );
    hub.lock().snooze(&id, NOW + HOUR, NOW).unwrap();
    assert_eq!(shown(&hub, &id), (Some(NOW + HOUR), None));
    hub.lock()
        .settle(&id, wire::SettledWhy::Manual, NOW)
        .unwrap();
    assert_eq!(shown(&hub, &id).0, None);
    let master = app.create("✓ Master", None).unwrap().thread.unwrap();
    {
        let mut state = hub.lock();
        state.has_master = true;
        state.masters.insert(master.clone());
        assert!(state.snooze(&master, NOW + HOUR, NOW).is_err());
        assert!(
            state
                .settle(&master, wire::SettledWhy::Manual, NOW)
                .is_err()
        );
    }
}

#[test]
fn a_snoozed_chat_wakes_when_its_time_comes_or_on_a_question_an_error_or_a_reply() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / a", None).unwrap();
    let id = destination.thread.clone().unwrap();
    sweep(&hub, NOW);
    hub.lock().snooze(&id, NOW + 10 * HOUR, NOW).unwrap();
    // Working on goes on asleep.
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).0.is_some());
    // A question wakes it.
    app.rename(&destination, "? vendetta / a").unwrap();
    sweep(&hub, NOW + 2);
    assert_eq!(shown(&hub, &id).0, None);
    // So does an approval, and a usage limit.
    for symbol in ["⚠", "◑"] {
        app.rename(&destination, "▶ vendetta / a").unwrap();
        sweep(&hub, NOW + 3);
        hub.lock().snooze(&id, NOW + 10 * HOUR, NOW).unwrap();
        sweep(&hub, NOW + 4);
        app.rename(&destination, &format!("{symbol} vendetta / a"))
            .unwrap();
        sweep(&hub, NOW + 5);
        assert_eq!(shown(&hub, &id).0, None, "{symbol}");
    }
    // A new reply wakes it; the owner's own message does not.
    app.rename(&destination, "✓ vendetta / a").unwrap();
    sweep(&hub, NOW + 6);
    hub.lock().snooze(&id, NOW + 10 * HOUR, NOW).unwrap();
    sweep(&hub, NOW + 7);
    hub.lock()
        .push_message(message("90001", Some(&id), Sender::Owner, "hi"));
    sweep(&hub, NOW + 8);
    assert!(shown(&hub, &id).0.is_some());
    hub.lock()
        .push_message(message("90002", Some(&id), Sender::Agent, "done"));
    sweep(&hub, NOW + 9);
    assert_eq!(shown(&hub, &id).0, None);
    // Its time comes.
    hub.lock().snooze(&id, NOW + HOUR, NOW).unwrap();
    sweep(&hub, NOW + 10);
    sweep(&hub, NOW + HOUR);
    assert_eq!(shown(&hub, &id).0, None);
}

#[test]
fn a_chat_that_asks_while_the_server_was_down_wakes_on_its_first_look() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("? vendetta / a", None).unwrap();
    let id = destination.thread.clone().unwrap();
    hub.lock().snooze(&id, NOW + 10 * HOUR, NOW).unwrap();
    // Nothing is known of it yet: what it asks now wakes it.
    hub.lock().life.clear();
    sweep(&hub, NOW + 1);
    assert_eq!(shown(&hub, &id).0, None);
}

#[test]
fn any_new_event_brings_a_settled_chat_back() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("✓ vendetta / a", None).unwrap();
    let id = destination.thread.clone().unwrap();
    sweep(&hub, NOW);
    let settle = |now: i64| {
        hub.lock()
            .settle(&id, wire::SettledWhy::Manual, now)
            .unwrap();
        sweep(&hub, now);
    };
    // Quiet: it stays settled.
    settle(NOW);
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).1.is_some());
    // A new prompt.
    hub.lock()
        .push_message(message("90001", Some(&id), Sender::Owner, "again"));
    sweep(&hub, NOW + 2);
    assert!(shown(&hub, &id).1.is_none());
    // A new reply.
    settle(NOW + 3);
    hub.lock()
        .push_message(message("90002", Some(&id), Sender::Agent, "ok"));
    sweep(&hub, NOW + 4);
    assert!(shown(&hub, &id).1.is_none());
    // A new turn, and a question.
    for symbol in ["▶", "?", "⚠"] {
        app.rename(&destination, "✓ vendetta / a").unwrap();
        sweep(&hub, NOW + 5);
        settle(NOW + 5);
        app.rename(&destination, &format!("{symbol} vendetta / a"))
            .unwrap();
        sweep(&hub, NOW + 6);
        assert!(shown(&hub, &id).1.is_none(), "{symbol}");
    }
}

#[test]
fn a_chat_idle_for_settle_after_settles_and_a_busy_one_does_not() {
    let (_directory, hub, mut app) = hub();
    let idle = app
        .create("✓ vendetta / idle", None)
        .unwrap()
        .thread
        .unwrap();
    let busy = app
        .create("▶ vendetta / busy", None)
        .unwrap()
        .thread
        .unwrap();
    // Off: nothing settles.
    sweep(&hub, NOW);
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &idle).1.is_none());
    hub.lock().set_settle_after(Some(0));
    sweep(&hub, NOW + 2);
    assert_eq!(
        shown(&hub, &idle).1,
        Some(wire::Settled {
            at_ms: NOW + 2,
            why: wire::SettledWhy::Idle
        })
    );
    assert!(shown(&hub, &busy).1.is_none());
    // Settling is quiet: a settled chat stays settled on the next look.
    sweep(&hub, NOW + 3);
    assert!(shown(&hub, &idle).1.is_some());
}

#[test]
fn an_exited_agents_final_reply_read_with_nothing_uncommitted_settles_it() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / task", None).unwrap();
    let id = destination.thread.clone().unwrap();
    let reply = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    app.rename(&destination, "■ vendetta / task").unwrap();
    sweep(&hub, NOW);
    // Unread: it stays. Read, with changes still uncommitted: it stays.
    hub.lock()
        .mark_reads(&[(Some(id.clone()), reply.parse().unwrap())])
        .unwrap();
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).1.is_none());
    // Read with a clean tree.
    let other = app.create("▶ vendetta / task2", None).unwrap();
    let id2 = other.thread.clone().unwrap();
    let reply = app
        .send_tracked(
            &other,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    app.rename(&other, "■ vendetta / task2").unwrap();
    hub.lock().clean.insert(id2.clone(), true);
    sweep(&hub, NOW + 2);
    hub.lock()
        .mark_reads(&[(Some(id2.clone()), reply.parse().unwrap())])
        .unwrap();
    sweep(&hub, NOW + 3);
    assert_eq!(
        shown(&hub, &id2).1.map(|s| s.why),
        Some(wire::SettledWhy::Read)
    );
}

#[test]
fn settle_after_reads_days_hours_and_off() {
    use crate::app::lifecycle::parse_settle_after;
    assert_eq!(parse_settle_after("7d").unwrap(), Some(7 * 24 * HOUR));
    assert_eq!(parse_settle_after("1d12h").unwrap(), Some(36 * HOUR));
    assert_eq!(parse_settle_after("off").unwrap(), None);
    for bad in ["", "7", "5m", "d", "7w"] {
        assert!(parse_settle_after(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_folder_has_something_uncommitted_when_git_says_so() {
    use crate::app::lifecycle::has_uncommitted;
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    // No repository: unknown, never clean.
    assert_eq!(has_uncommitted(dir.path()), None);
    git(&["init", "-q"]);
    assert_eq!(has_uncommitted(dir.path()), Some(false));
    fs::write(dir.path().join("a"), "x").unwrap();
    assert_eq!(has_uncommitted(dir.path()), Some(true));
    git(&["add", "a"]);
    git(&["commit", "-q", "-m", "a"]);
    assert_eq!(has_uncommitted(dir.path()), Some(false));
}

#[test]
fn a_long_dirty_listing_is_read_without_waiting_for_git_to_exit() {
    use crate::app::lifecycle::has_uncommitted;
    let dir = tempfile::tempdir().unwrap();
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success();
    assert!(ok);
    for n in 0..3000 {
        fs::write(
            dir.path().join(format!("{n:0>40}-a-rather-long-file-name")),
            "x",
        )
        .unwrap();
    }
    let started = Instant::now();
    assert_eq!(has_uncommitted(dir.path()), Some(true));
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_manually_woken_idle_chat_stays_awake() {
    let (_directory, hub, mut app) = hub();
    let id = app.create("✓ vendetta / a", None).unwrap().thread.unwrap();
    hub.lock().set_settle_after(Some(24 * HOUR));
    sweep(&hub, NOW);
    // Idle for two days: it settles on its own; the owner brings it back.
    sweep(&hub, NOW + 48 * HOUR);
    assert_eq!(
        shown(&hub, &id).1.map(|s| s.why),
        Some(wire::SettledWhy::Idle)
    );
    hub.lock().unsettle(&id, NOW + 48 * HOUR).unwrap();
    sweep(&hub, NOW + 48 * HOUR + 1000);
    assert!(shown(&hub, &id).1.is_none());
    // Snoozed for longer than settle_after: it wakes without settling.
    hub.lock()
        .snooze(&id, NOW + 100 * HOUR, NOW + 48 * HOUR)
        .unwrap();
    sweep(&hub, NOW + 101 * HOUR);
    let wake = shown(&hub, &id);
    assert_eq!((wake.0, wake.1), (None, None));
    sweep(&hub, NOW + 101 * HOUR + 1000);
    assert!(shown(&hub, &id).1.is_none());
    // A day after waking, it settles again.
    sweep(&hub, NOW + 126 * HOUR);
    assert!(shown(&hub, &id).1.is_some());
}

#[test]
fn idle_time_survives_a_restart() {
    let (_directory, hub, mut app) = hub();
    let id = app.create("✓ vendetta / a", None).unwrap().thread.unwrap();
    hub.lock().set_settle_after(Some(24 * HOUR));
    // Nothing is known of the chat, as just after a restart: its age counts.
    hub.lock().persisted.topics.get_mut(&id).unwrap().created_ms = NOW - 30 * HOUR;
    hub.lock().life.clear();
    sweep(&hub, NOW);
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).1.is_some());
}

#[test]
fn a_final_reply_read_before_the_folder_check_ends_still_settles() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / task", None).unwrap();
    let id = destination.thread.clone().unwrap();
    let reply = app
        .send_tracked(
            &destination,
            &rendered(json!({"text":"Done.","format":"markdown"})),
        )
        .unwrap();
    app.rename(&destination, "■ vendetta / task").unwrap();
    sweep(&hub, NOW);
    hub.lock()
        .mark_reads(&[(Some(id.clone()), reply.parse().unwrap())])
        .unwrap();
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).1.is_none());
    // The check was started, reads nothing yet, then comes back clean.
    hub.lock().clean_pending.insert(id.clone());
    hub.lock().set_clean(&id, Some(true));
    sweep(&hub, NOW + 2);
    assert_eq!(
        shown(&hub, &id).1.map(|s| s.why),
        Some(wire::SettledWhy::Read)
    );
    // A look overtaken by a new event is dropped.
    hub.lock().set_clean(&id, Some(false));
    assert_eq!(hub.lock().clean.get(&id), Some(&true));
}

#[test]
fn an_active_chat_is_not_settled_by_a_restart() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / a", None).unwrap();
    let id = destination.thread.clone().unwrap();
    hub.lock().set_settle_after(Some(24 * HOUR));
    hub.lock().persisted.topics.get_mut(&id).unwrap().created_ms = NOW - 30 * 24 * HOUR;
    // It worked this hour: the sweep saved when it last did something.
    sweep(&hub, NOW);
    app.rename(&destination, "✓ vendetta / a").unwrap();
    sweep(&hub, NOW + 1);
    assert_eq!(hub.lock().topic(&id).unwrap().last_active_ms, Some(NOW + 1));
    // The plugin restarts: no messages, nothing seen. Its recent activity stands.
    {
        let mut state = hub.lock();
        state.life.clear();
        state.messages.clear();
        state.life_swept = None;
    }
    sweep(&hub, NOW + 2000);
    sweep(&hub, NOW + 4000);
    assert!(shown(&hub, &id).1.is_none());
    // A day on, it has sat idle long enough.
    sweep(&hub, NOW + 25 * HOUR);
    assert_eq!(
        shown(&hub, &id).1.map(|s| s.why),
        Some(wire::SettledWhy::Idle)
    );
}

#[test]
fn a_folder_git_cannot_read_is_checked_once_for_each_state() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / task", None).unwrap();
    let id = destination.thread.clone().unwrap();
    app.send_tracked(
        &destination,
        &rendered(json!({"text":"Done.","format":"markdown"})),
    )
    .unwrap();
    app.rename(&destination, "■ vendetta / task").unwrap();
    {
        let mut state = hub.lock();
        state.checkouts.insert(
            id.clone(),
            wire::TopicCheckout {
                place: "host".into(),
                path: "/nonexistent".into(),
                name: "x".into(),
                branch: None,
                cwd: None,
            },
        );
        state.read_pending.insert(id.clone());
    }
    let asked = hub.lock().clean_checks();
    assert_eq!(asked.len(), 1);
    // No answer: noted, never asked again, and reading no longer settles it.
    hub.lock().set_clean(&id, None);
    assert!(hub.lock().clean_checks().is_empty());
    assert!(!hub.lock().read_pending.contains(&id));
}

#[test]
fn git_changes_reach_each_chat_once_and_only_when_they_change() {
    let (_directory, hub, mut app) = hub();
    let id = app.create("▶ vendetta / a", None).unwrap().thread.unwrap();
    hub.lock()
        .conversation_keys
        .insert(id.clone(), "key-a".into());
    let events = |hub: &Hub| {
        hub.lock()
            .recorded()
            .iter()
            .filter(|(_, event)| event.contains("\"type\":\"topic\"") && event.contains("\"git\""))
            .count()
    };
    let totals = |added| {
        let mut git = pull(7, wire::PullState::Open);
        git.added = added;
        [("key-a".to_owned(), git)].into()
    };
    assert!(hub.lock().set_git(totals(3)));
    assert_eq!(events(&hub), 1);
    // The totals change: one more event, not two.
    assert!(hub.lock().set_git(totals(4)));
    assert_eq!(events(&hub), 2);
    // The same again: nothing.
    assert!(!hub.lock().set_git(totals(4)));
    assert_eq!(events(&hub), 2);
}

fn pull(number: u32, state: wire::PullState) -> wire::TopicGit {
    wire::TopicGit {
        added: 3,
        removed: 1,
        pr: Some(wire::TopicPull { number, state }),
    }
}

#[test]
fn a_chat_whose_pull_request_merged_or_closed_settles_once_its_turn_ended() {
    let (_directory, hub, mut app) = hub();
    let destination = app.create("▶ vendetta / a", None).unwrap();
    let id = destination.thread.clone().unwrap();
    hub.lock()
        .conversation_keys
        .insert(id.clone(), "key-a".into());
    let git = |state: Option<wire::PullState>| {
        hub.lock().set_git(
            state
                .map(|state| [("key-a".to_owned(), pull(7, state))].into())
                .unwrap_or_default(),
        )
    };
    sweep(&hub, NOW);
    // The totals reach the chat's topic event.
    git(Some(wire::PullState::Open));
    assert_eq!(
        last_topic(&hub)["git"]["pr"],
        json!({"number": 7, "state": "open"})
    );
    sweep(&hub, NOW + 1);
    assert!(shown(&hub, &id).1.is_none());
    // Merged, but its agent still works: it stays.
    git(Some(wire::PullState::Merged));
    sweep(&hub, NOW + 2);
    assert!(shown(&hub, &id).1.is_none());
    // Its turn ends: it settles.
    app.rename(&destination, "✓ vendetta / a").unwrap();
    sweep(&hub, NOW + 3);
    sweep(&hub, NOW + 4);
    assert_eq!(
        shown(&hub, &id).1.map(|s| s.why),
        Some(wire::SettledWhy::PrMerged)
    );
    // A new reply brings it back, and the same pull request never settles it again.
    hub.lock()
        .push_message(message("90001", Some(&id), Sender::Agent, "one more thing"));
    sweep(&hub, NOW + 5);
    assert!(shown(&hub, &id).1.is_none());
    sweep(&hub, NOW + 6);
    sweep(&hub, NOW + 7);
    assert!(shown(&hub, &id).1.is_none());
    // A closed pull request is another state: it settles again, with its own reason.
    git(Some(wire::PullState::Closed));
    sweep(&hub, NOW + 8);
    assert_eq!(
        shown(&hub, &id).1.map(|s| s.why),
        Some(wire::SettledWhy::PrClosed)
    );
    // The totals going leaves the chat as it is.
    git(None);
    assert!(last_topic(&hub).get("git").is_none());
}

#[test]
fn a_chat_is_put_away_until_its_snooze_ends_or_it_is_back_and_the_master_never() {
    let (_directory, hub, mut app) = hub();
    let ids: Vec<String> = (0..3).map(|_| topic(&mut app).thread.unwrap()).collect();
    let mut state = hub.lock();
    for (id, key) in ids.iter().zip(["snoozed", "settled", "master"]) {
        state.conversation_keys.insert(id.clone(), key.into());
    }
    let saved = HashMap::new();
    assert!(state.chats_put_away(&saved, NOW).is_empty());
    let before = state.put_away_changes();
    state.snooze(&ids[0], NOW + HOUR, NOW).unwrap();
    for id in &ids[1..] {
        state.settle(id, wire::SettledWhy::Manual, NOW).unwrap();
    }
    assert!(state.put_away_changes() > before);
    state.has_master = true;
    state.masters.insert(ids[2].clone());
    let away = |state: &State, now| -> BTreeMap<String, Away> {
        state.chats_put_away(&saved, now).into_iter().collect()
    };
    let both = [("settled", Away::Settled), ("snoozed", Away::Snoozed)];
    assert_eq!(
        away(&state, NOW + HOUR - 1),
        both.map(|(key, why)| (key.to_owned(), why)).into()
    );
    assert_eq!(
        away(&state, NOW + HOUR),
        [("settled".to_owned(), Away::Settled)].into(),
        "awake at its very time, before any sweep"
    );
    // After a restart the router has not reported its chats yet: its file names them.
    state.conversation_keys.clear();
    let keys = ["snoozed", "settled", "master"].map(str::to_owned);
    let saved: HashMap<String, String> = keys.into_iter().zip(ids).collect();
    let away: BTreeMap<String, Away> = state.chats_put_away(&saved, NOW).into_iter().collect();
    assert_eq!(away, both.map(|(key, why)| (key.to_owned(), why)).into());
}
