//! A chat that goes on at another computer, broken off after each step of the way: it is whole, and
//! goes on, on exactly one of the two, whether the move goes on then or is given up.

use super::reopen_elsewhere::live;
use super::*;
use crate::worker::moves::BREAKS;
use vendetta_agents::agents::{
    group_members, harness, history, homes,
    message_log::{inbox, turns},
};
use vendetta_layers_testing::CARRIED;
use vendetta_protocol::{
    group_prompt,
    rpc::{
        groups::Place,
        homes::{HomeStands, HomeState},
    },
};

const SESSION: &str = "one";
const SAID: &str = "{\"type\":\"message\",\"text\":\"said at a\"}\n";

fn key() -> String {
    key_of(SESSION)
}

fn ask(worker: &Worker, method: &str, params: Value) -> Result<Value> {
    (worker.0).run(|| vendetta_base::link::ask_coordinator(method, params, Duration::from_secs(10)))
}

/// Two computers, and a chat at the first with a file of its own, of which the coordinator has all.
struct Desk {
    coordinator: Coordinator,
    a: Worker,
    b: Worker,
    b_id: String,
    chat: String,
    transcript: String,
    starts: PathBuf,
    _programs: tempfile::TempDir,
}

fn carried(worker: &Worker) -> PathBuf {
    worker.0.agents_dir().join("fixture-home/carried")
}

pub(super) fn key_of(session: &str) -> String {
    vendetta_protocol::conversation_key("", CARRIED, 0, "", session)
}

/// Has `worker` have these past chats, in no project. It starts again: a chat known from the start has
/// its files copied at once.
pub(super) fn past(worker: &mut Worker, sessions: &[&str]) {
    past_in(worker, "", sessions, false);
}

/// Saves a message for the past chat `session` that starts it, whose request is its name.
pub(super) fn say(session: &str) {
    crate::control::methods::save_moved(&key_of(session), session, "words").unwrap();
}

/// [`past`], in the folder `at`, each with a message that waits for it when it `says` one.
fn past_in(worker: &mut Worker, at: &str, sessions: &[&str], says: bool) {
    worker.0.launcher(false);
    let folder = carried(worker).join("work-at-a");
    std::fs::create_dir_all(&folder).unwrap();
    worker.0.run(|| {
        for session in sessions {
            let (project, cwd) =
                vendetta_agents::agents::chats::place("", at, Some(session)).unwrap();
            let header = json!({"type": "session", "id": session, "cwd": cwd});
            let file = folder.join(format!("{session}.jsonl"));
            std::fs::write(&file, format!("{header}\n{SAID}")).unwrap();
            history::note_moved(&key_of(session), session, (&project, &cwd), &file).unwrap();
            if says {
                say(session);
            }
        }
    });
    let next = (worker.0).leave(&[
        "VENDETTA_TEST_INBOX_STARTED_MS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_NOSYSTEM",
    ]);
    let next = next.unwrap();
    worker.0.come_back(next).unwrap();
}

fn desk() -> Desk {
    desk_in(None)
}

/// [`desk`], the chat being in the checkout of the repository at `url` that only the first has.
fn desk_in(project: Option<(&Forge, &str)>) -> Desk {
    desk_with(project, &[SESSION], true)
}

/// [`desk`], the first computer having these chats, each with a message that waits when it `says` one;
/// where it does not, their harness is there too.
fn desk_with(project: Option<(&Forge, &str)>, sessions: &[&str], says: bool) -> Desk {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("INBOX_AGAIN", "100"),
        ("CHAT_MOVES_AGAIN", "100"),
        ("MESSAGE_LOG_FIRST", "100"),
        ("MESSAGE_LOG_LIST", "200"),
    ]);
    let programs = vendetta_layers_testing::tempdir().unwrap();
    // How it was started, and where: its agent itself ends at once.
    let (program, starts) = (
        programs.path().join("carried"),
        programs.path().join("starts"),
    );
    let script = format!("#!/bin/sh\necho \"$PWD $*\" >> '{}'\n", starts.display());
    std::fs::write(&program, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let toml = format!("[harnesses.carried]\ncommand = [{program:?}]\n");

    let coordinator = Coordinator::start("");
    let forge = project.map(|(forge, _)| forge);
    let mut a = Worker::with_tmux("a", forge, |_| match says {
        true => String::new(),
        false => toml.clone(),
    });
    let b = Worker::with_tmux("b", forge, |_| toml.clone());
    b.0.launcher(false);
    let large = carried(&a).join("work-at-a").join(SESSION);
    std::fs::create_dir_all(&large).unwrap();
    std::fs::write(large.join("large.txt"), "a large output").unwrap();
    let checkout = a.0.dir.join("shop");
    if let Some((forge, url)) = project {
        forge.clone(url, &checkout);
    }
    let at = project.map_or("", |_| checkout.to_str().unwrap());
    past_in(&mut a, at, sessions, says);
    let transcript = Desk::found(&a).unwrap();
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    wait(
        || "both its files are in the copy".into(),
        || {
            let copied = super::message_logs::Copies(&coordinator).sessions(&a_id)?;
            let has = |text: &str| copied.iter().any(|file| file == text.as_bytes());
            (has(&transcript) && has("a large output")).then_some(())
        },
    );
    Desk {
        coordinator,
        chat: vendetta_protocol::worker_key(&a_id, &key()).unwrap(),
        a,
        b,
        b_id,
        transcript,
        starts,
        _programs: programs,
    }
}

impl Desk {
    fn stands(&self) -> HomeStands {
        let stands = wait(
            || "a is linked".into(),
            || ask(&self.a, "home_stands", json!({"chat": self.chat})).ok(),
        );
        serde_json::from_value(stands).unwrap()
    }

    /// Has it moved, as the owner does who was told what its copy may lack.
    fn move_to(&self, to: &str) -> Value {
        let mut asked = json!({"agent": key(), "to": to});
        let deadline = Instant::now() + WAIT;
        loop {
            let error = match self.a.try_owner("move_agent", asked.clone()) {
                Ok(moved) => return moved,
                Err(error) => format!("{error:#}"),
            };
            assert!(Instant::now() < deadline, "it moves to {to}: {error}");
            // What it said is still in no transcript, so no more can be told; the files are all there.
            if error.contains("copy_unclear: ") {
                asked["knowing"] = "copy_unclear".into();
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether `worker` may write to the chat.
    fn writes(worker: &Worker) -> bool {
        worker.0.run(|| homes::ensure_here(&key())).is_ok()
    }

    /// What `worker` finds as the chat's transcript.
    fn found(worker: &Worker) -> Option<String> {
        let found = (worker.0).run(|| harness::sessions::locate(CARRIED, SESSION, None));
        // It may go just then, while it is looked for or read.
        std::fs::read_to_string(found.ok()??.path).ok()
    }

    /// The states of the messages that say where it goes on.
    fn firsts(&self) -> Vec<(inbox::State, u8)> {
        let request = |term| {
            let hash = vendetta_message_log::hash(key().as_bytes());
            format!("moved-{term}-{}", &hash[..32])
        };
        let found = |term| (self.b.0).run(|| inbox::find(&request(term))).unwrap();
        (1..9)
            .filter_map(found)
            .map(|message| {
                let starts = message.kept.starts.map_or(0, |starts| starts.times);
                (message.state, starts)
            })
            .collect()
    }

    fn settled_at_b(&self) {
        wait(
            || format!("it lives at b: {:?}", self.stands()),
            || {
                let home = self.stands().home?;
                let there = home.home == self.b_id && home.state == HomeState::Settled;
                (there && Self::writes(&self.b) && !Self::writes(&self.a)).then_some(())
            },
        );
        assert_eq!(Self::found(&self.b).as_ref(), Some(&self.transcript));
        let large = carried(&self.b).join("work-at-a").join(SESSION);
        assert_eq!(
            std::fs::read_to_string(large.join("large.txt")).unwrap(),
            "a large output"
        );
        // Started here, in a folder of this computer, from that file.
        let started = wait(
            || format!("it is started at b: {:?}", self.firsts()),
            || {
                let started = std::fs::read_to_string(&self.starts).ok()?;
                started.ends_with('\n').then_some(started)
            },
        );
        let started = started.lines().next().unwrap();
        assert!(started.contains(b_folder(&self.b).as_str()), "{started}");
        assert!(started.ends_with("/work-at-a/one.jsonl"), "{started}");
        let firsts = self.firsts();
        let goes = |first: &&(inbox::State, u8)| first.0 != inbox::State::Cancelled;
        assert_eq!(firsts.iter().filter(goes).count(), 1, "{firsts:?}");
        wait(
            || "what was fetched goes".into(),
            || {
                let left = std::fs::read_dir(self.b.state().join("moves"));
                (left.map_or(0, Iterator::count) == 0).then_some(())
            },
        );
    }
}

fn b_folder(b: &Worker) -> String {
    let saved = (b.0).run(|| vendetta_agents::agents::folders::saved(CARRIED, SESSION));
    saved.unwrap().unwrap()
}

/// Moves it with `b` breaking off after `step`, up to there.
fn broken(desk: &Desk, step: &'static str) {
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = Some(step));
    desk.move_to("b");
    let trouble = wait(
        || format!("it breaks off after {step}: {:?}", desk.stands()),
        || desk.stands().trouble,
    );
    assert!(trouble.contains(step), "{trouble}");
    // Nobody writes, and all of it is at a, as it was.
    wait(
        || format!("{step}: nobody writes"),
        || (!Desk::writes(&desk.a) && !Desk::writes(&desk.b)).then_some(()),
    );
    assert_eq!(Desk::found(&desk.a).as_ref(), Some(&desk.transcript));
    assert!(!desk.starts.exists(), "{step}: nothing starts it yet");
}

/// The alerts of `worker` that say a move is stuck.
fn stuck(worker: &Worker) -> Vec<String> {
    let listed = worker.call("alerts", json!({}));
    let alerts = listed["alerts"].as_array().unwrap().iter();
    let texts = alerts.filter_map(|alert| alert["text"].as_str());
    let stuck = texts.filter(|text| text.contains("is stuck moving: "));
    stuck.map(str::to_owned).collect()
}

/// A chat that left runs nowhere: where it is to go, the owner is told once what keeps it from going
/// on, and where it was, once, that nobody took it.
#[test]
fn a_move_that_gets_stuck_tells_the_owner_once() {
    let desk = desk();
    timers(&[("CHAT_MOVES_TELL_LEFT", "500")]);
    broken(&desk, "noted");
    let see = format!("See: vendetta agent move {}", key());
    let sides = [(&desk.b, "noted"), (&desk.a, "has not taken it yet")];
    let told = |worker: &Worker, why: &str| {
        let mut told = stuck(worker);
        told.retain(|text| text.contains(why));
        told
    };
    for (worker, why) in sides {
        let said = wait(
            || format!("the owner is told {why}: {:?}", stuck(worker)),
            || told(worker, why).into_iter().next(),
        );
        assert!(said.ends_with(&see), "{said}");
    }
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    desk.settled_at_b();
    for (worker, why) in sides {
        let said = told(worker, why);
        assert_eq!(said.len(), 1, "once, however often it was tried: {said:?}");
    }
}

/// Of a chat that goes on from its transcript alone too, the other computer is asked before its agent
/// is stopped.
#[test]
fn a_computer_that_lacks_the_harness_refuses_before_anything_is_stopped() {
    let desk = desk_with(None, &[SESSION], false);
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    let [program, away] = ["carried", "away"].map(|name| desk._programs.path().join(name));
    std::fs::rename(&program, &away).unwrap();
    let moves = json!({"agent": key(), "to": "b", "knowing": "copy_unclear"});
    let refused = wait(
        || "it is refused".into(),
        || {
            let error = desk.a.try_owner("move_agent", moves.clone());
            let error = format!("{:#}", error.expect_err("it moves to where it can't run"));
            error.contains("unsupported: ").then_some(error)
        },
    );
    assert!(refused.contains("carried"), "{refused}");
    assert_eq!(desk.stands().home, None);
    assert!(!agent.exited(&desk) && Desk::writes(&desk.a), "it runs on");
    std::fs::rename(&away, &program).unwrap();
    desk.move_to("b");
    desk.settled_at_b();
}

const STEPS: [&str; 5] = ["fetched", "folder", "placed", "noted", "said"];

/// `b` is killed after `step` and starts again.
fn goes_on(step: &'static str) {
    let mut desk = desk();
    broken(&desk, step);
    let next = desk.b.0.leave(&[]).unwrap();
    desk.b.0.come_back(next).unwrap();
    desk.settled_at_b();
}

/// Moved back after `step`: a goes on with all, and b with nothing.
fn given_up(step: &'static str) {
    let desk = desk();
    broken(&desk, step);
    desk.move_to("a");
    wait(
        || format!("{step}: it lives at a: {:?}", desk.stands()),
        || Desk::writes(&desk.a).then_some(()),
    );
    assert_eq!(Desk::found(&desk.a).as_ref(), Some(&desk.transcript));
    let left = || {
        let moves = std::fs::read_dir(desk.b.state().join("moves"));
        moves.map_or(0, Iterator::count)
    };
    wait(
        || format!("{step}: b keeps nothing to go on with: {:?}", desk.firsts()),
        || {
            let waits = (desk.firsts().iter()).any(|(state, _)| *state == inbox::State::Waiting);
            (left() == 0 && !waits && !Desk::writes(&desk.b)).then_some(())
        },
    );
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    wait(
        || format!("{step}: nor what it put there"),
        || {
            let listed = (desk.b.0).run(|| history::recorded(&key()).len());
            (listed == 0 && Desk::found(&desk.b).is_none()).then_some(())
        },
    );
    assert!(!desk.starts.exists(), "{step}");
}

/// With the file its harness goes on from, and what lies beside that one.
#[test]
fn all_that_was_put_there_goes_when_it_is_given_up() {
    let desk = desk();
    let file = |worker: &Worker, end: &str| {
        let folder = carried(worker).join("work-at-a");
        folder.join(format!("{SESSION}.db{end}"))
    };
    std::fs::write(file(&desk.a, ""), "1 as this one reads it").unwrap();
    broken(&desk, "placed");
    let all = ["", "-wal", "-shm"].map(|end| file(&desk.b, end));
    assert!(all[0].exists());
    std::fs::write(&all[1], "logged").unwrap();
    std::fs::write(&all[2], "").unwrap();
    desk.move_to("a");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    wait(
        || format!("nothing is left at b: {all:?}"),
        || (!all.iter().any(|path| path.exists())).then_some(()),
    );
    assert!(file(&desk.a, "").exists());
}

macro_rules! at {
    ($($name:ident $given:ident $step:literal;)*) => {$(
        #[test]
        fn $name() {
            goes_on($step);
        }
        #[test]
        fn $given() {
            given_up($step);
        }
    )*};
}
at! {
    it_goes_on_after_a_break_once_fetched it_can_be_given_up_once_fetched "fetched";
    it_goes_on_after_a_break_once_its_folder_is_known it_can_be_given_up_once_its_folder_is_known "folder";
    it_goes_on_after_a_break_once_its_files_are_there it_can_be_given_up_once_its_files_are_there "placed";
    it_goes_on_after_a_break_once_it_is_listed it_can_be_given_up_once_it_is_listed "noted";
    it_goes_on_after_a_break_once_its_first_message_is_saved it_can_be_given_up_once_its_first_message_is_saved "said";
}

#[test]
fn it_goes_through_each_step_once() {
    let desk = desk();
    desk.move_to("b");
    desk.settled_at_b();
    assert_eq!(desk.b.0.run(|| BREAKS.lock().unwrap().1.clone()), STEPS);
}

/// The coordinator goes away while the file comes, and while it is told that all is there.
#[test]
fn it_goes_on_after_the_link_was_cut() {
    let desk = desk();
    broken(&desk, "said");
    desk.coordinator.cut();
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    assert!(!Desk::writes(&desk.a) && !Desk::writes(&desk.b));
    desk.coordinator.restore();
    desk.settled_at_b();
}

/// Killed before it started its agent, which lives there by then.
#[test]
fn it_is_started_after_a_restart_too() {
    let mut desk = desk();
    broken(&desk, "said");
    let there = StandIn::of(&desk.b, "b");
    let next = desk.b.0.leave(&[]).unwrap();
    // The word that all is there arrived, and its answer did not.
    let of = json!({"conversation": key(), "term": desk.stands().home.unwrap().term});
    let link = there.link(&desk.coordinator, refuse_all());
    link.call("home_settle", of).unwrap();
    link.close();
    assert!(!Desk::writes(&desk.a) && !desk.starts.exists());
    desk.b.0.come_back(next).unwrap();
    desk.settled_at_b();
}

/// Of its project only the first has a checkout.
#[test]
fn its_project_is_cloned_where_it_is_not_yet() {
    let forge = Forge::new();
    let url = forge.repo("team/shop", &[("a.txt", "x")]);
    let desk = desk_in(Some((&forge, &url)));
    // One that was cut off left this.
    let part = desk.b.0.run(|| {
        let config = vendetta_base::config::load_current().unwrap();
        let checkouts = vendetta_people::people::sandboxes::checkouts_folder(&config.sandboxes);
        checkouts.join(".shop.cloning")
    });
    std::fs::create_dir_all(part.join(".git")).unwrap();
    std::fs::write(part.join("half.txt"), "x").unwrap();
    desk.move_to("b");
    desk.settled_at_b();
    let folder = PathBuf::from(b_folder(&desk.b));
    assert_ne!(folder, desk.a.0.dir.join("shop"));
    assert!(folder.join("a.txt").is_file(), "{folder:?}");
    assert!(!folder.join("half.txt").exists() && !part.exists());
}

/// Who may delete a chat may move it, and nobody else; a kept one is the owner's alone.
#[test]
fn only_its_owner_and_its_manager_move_a_chat() {
    let desk = desk();
    let [manager, other] = ["manager", "other"].map(|name| {
        let folder = desk.a.0.dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        desk.a.0.start_agent(&folder, name)
    });
    let lead = vendetta_protocol::conversation_key("", "fixture", 0, "", "manager");
    for name in ["manager", "other"] {
        let agent = vendetta_protocol::conversation_key("", "fixture", 0, "", name);
        wait(|| format!("{name} is listed"), || live(&desk.a, &agent));
    }
    desk.a.owner(
        "assign_agents",
        json!({"manager": lead, "members": [key()]}),
    );
    let asks = |agent: &crate::world::Agent| {
        let asked = json!({"agent": key(), "to": "b", "knowing": "copy_unclear"});
        let answer = desk.a.0.as_agent(agent, "move_agent", asked);
        answer.map_err(|error| format!("{error:#}"))
    };
    let refused = |agent: &crate::world::Agent, why: &str| {
        let error = asks(agent).unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    refused(&other, "owner_only: a manager moves only");
    let keep = |keep: bool| {
        desk.a
            .owner("keep_agents", json!({"agents": [key()], "kept": keep}))
    };
    keep(true);
    refused(&manager, "owner_only: The owner keeps");
    assert!(desk.stands().home.is_none());
    keep(false);
    wait(
        || format!("its manager moves it: {:?}", asks(&manager)),
        || asks(&manager).ok(),
    );
    refused(&other, "owner_only: a manager moves only");
    desk.settled_at_b();
}

/// Given up while b was off, which had saved a first message by then, and begun again as soon as it is
/// back: its agent is told once where it is.
#[test]
fn a_first_message_of_a_move_given_up_is_taken_back_by_the_next() {
    let mut desk = desk();
    broken(&desk, "said");
    let next = desk.b.0.leave(&[]).unwrap();
    desk.move_to("a");
    desk.b.0.come_back(next).unwrap();
    desk.move_to("b");
    desk.settled_at_b();
    assert_eq!(desk.firsts()[0].0, inbox::State::Cancelled);
}

/// What only the chat's own computer knows it says as it is asked, whatever its last list had.
#[test]
fn its_own_computer_says_whether_it_runs_and_who_may_move_it() {
    let desk = desk();
    let moves = |chat: &str, to: &str, term: i64, for_manager: bool| {
        let asked = json!({"chat": chat, "to": to, "term": term, "for_manager": for_manager,
            "knowing": "copy_unclear"});
        ask(&desk.b, "home_move", asked).map_err(|error| format!("{error:#}"))
    };
    let refused = |moved: Result<Value, String>, why: &str| {
        let error = moved.unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    let (a_id, _) = vendetta_protocol::worker_identity(&desk.chat).unwrap();

    // One started a moment ago is in no list yet: its computer still sees it running, so moving waits.
    desk.a.owner("list_agents", json!({}));
    let folder = desk.a.0.dir.join("fresh");
    std::fs::create_dir_all(&folder).unwrap();
    let fresh_agent = desk.a.0.start_agent(&folder, "fresh");
    desk.a.0.status(&fresh_agent, json!({"state": "running"}));
    let fresh = vendetta_protocol::conversation_key("", "fixture", 0, "", "fresh");
    let fresh = vendetta_protocol::worker_key(a_id, &fresh).unwrap();
    let taker = StandIn::join(&desk.coordinator, "taker");
    let _link = taker.link(&desk.coordinator, takes_chats());
    let fresh_moved = ask(
        &desk.b,
        "home_move",
        json!({"chat": fresh, "to": taker.id, "term": 1, "project": "chats", "knowing": "copy_unclear"}),
    )
    .unwrap();
    assert_eq!(fresh_moved["state"], "waiting", "{fresh_moved}");

    // One that no list can show runs all the same: with stop=now it enters `waiting` (now=true),
    // and its computer reports `chat_runs` trouble because it cannot be stopped through a listing.
    let mut process = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    (desk.a.0).run(|| {
        let mut entry = history::recorded(&key()).remove(0);
        entry.pid = process.id();
        entry.boot = vendetta_ui_common::process::boot_id().into();
        entry.process_start = vendetta_protocol_rt::process::process_start(entry.pid);
        // A listing holds the history for a moment, as it looks for what expired.
        wait(
            || "its record is saved".into(),
            || history::save_before_idle_stop(&entry).ok(),
        );
        assert_eq!(history::running(&key()).len(), 1);
    });
    let stop_now = ask(
        &desk.b,
        "home_move",
        json!({"chat": desk.chat, "to": desk.b_id, "term": 1, "for_manager": false,
            "knowing": "copy_unclear", "stop": "now"}),
    )
    .unwrap();
    assert_eq!(stop_now["state"], "waiting", "{stop_now}");
    assert_eq!(stop_now["now"], true, "{stop_now}");
    wait(
        || format!("stop=now reports chat_runs trouble: {:?}", desk.stands()),
        || {
            desk.stands()
                .trouble
                .filter(|why| why.contains("chat_runs: "))
        },
    );
    // Give up the move back to `a` (term 2 -> settled at term 3), then end the stray process.
    let given_up = moves(&desk.chat, a_id, 2, false).unwrap();
    assert_eq!(given_up["state"], "settled", "{given_up}");
    assert_eq!(given_up["term"], 3, "{given_up}");
    process.kill().unwrap();
    process.wait().unwrap();

    let keep = |kept: bool| {
        desk.a
            .owner("keep_agents", json!({"agents": [key()], "kept": kept}))
    };
    keep(true);
    refused(moves(&desk.chat, &desk.b_id, 3, true), "owner_only: ");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = Some("fetched"));
    moves(&desk.chat, &desk.b_id, 3, false).unwrap();
    // Nor does a manager end what the owner began.
    refused(moves(&desk.chat, a_id, 4, true), "owner_only: ");
    keep(false);
    let given_up = moves(&desk.chat, a_id, 4, true).unwrap();
    assert_eq!(given_up["state"], "settled", "{given_up}");
}

/// An agent without a terminal that was just resumed, whose keeper died before a scan saw it, is only
/// in what that keeper noted: its chat stays until it ended.
#[test]
fn an_agent_only_its_keeper_noted_holds_its_chat_here() {
    let desk = desk();
    let mut process = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    (desk.a.0).run(|| {
        let keep = vendetta_harness::native::keep_directory();
        std::fs::create_dir_all(&keep).unwrap();
        let noted = json!({"provider": CARRIED, "pid": process.id(), "session": SESSION,
            "start": vendetta_protocol_rt::process::process_start(process.id()),
            "running": false, "unread": [], "half": false});
        std::fs::write(keep.join("one.json"), noted.to_string()).unwrap();
        assert!(history::running(&key()).is_empty(), "no scan has seen it");
    });
    let asked = json!({"chat": desk.chat, "to": desk.b_id, "term": 1, "for_manager": false,
        "knowing": "copy_unclear", "stop": "now"});
    let moved = ask(&desk.b, "home_move", asked).unwrap();
    assert_eq!(moved["state"], "waiting", "{moved}");
    wait(
        || format!("its computer says that it runs: {:?}", desk.stands()),
        || {
            let trouble = desk.stands().trouble?;
            trouble.contains("chat_runs: ").then_some(())
        },
    );
    assert!(desk.firsts().is_empty(), "nothing starts at b");
    process.kill().unwrap();
    process.wait().unwrap();
    desk.settled_at_b();
}

/// The Master stays, and so does what a project's file starts; a manager moves nothing of a computer
/// that can't say whether the owner keeps it.
#[test]
fn a_chat_that_stays_where_it_is_is_told_by_its_computer() {
    timers(&[("COORDINATOR_POLL", "100")]);
    let coordinator = Coordinator::start("");
    let to = Worker::start("to", "");
    let to_id = to.join(&coordinator, "to");
    let from = StandIn::join(&coordinator, "from");
    let chat = vendetta_protocol::worker_key(&from.id, &key()).unwrap();
    let moves = |for_manager: bool| {
        let asked = json!({"chat": chat, "to": to_id, "term": 1, "for_manager": for_manager});
        format!("{:#}", ask(&to, "home_move", asked).unwrap_err())
    };
    let says = |what: &'static str| -> Answer {
        Arc::new(move |method, _| {
            let mut stood = json!({"runs": false, "files": [], "kept": false, "declared": false,
                "master": false});
            stood[what] = true.into();
            match method {
                "chat_stands" => Ok(stood),
                _ => Ok(json!({})),
            }
        })
    };
    for (what, for_manager, why) in [
        ("master", false, "The Master is never moved"),
        ("declared", false, "declared: "),
        ("kept", true, "owner_only: "),
        ("kept", false, "no copy of that computer"),
    ] {
        let link = from.link(&coordinator, says(what));
        wait(
            || format!("{what}: {}", moves(for_manager)),
            || moves(for_manager).contains(why).then_some(()),
        );
        link.close();
    }
    wait(
        || format!("it is off: {}", moves(true)),
        || {
            let error = moves(true);
            (error.contains("worker_unreachable: ") && error.contains("the owner can move it"))
                .then_some(())
        },
    );
}

/// Of a harness that goes on from another file than the transcript: the other computer is asked first,
/// and its copy must have that file, whatever its owner knows.
#[test]
fn what_a_chat_goes_on_from_goes_along_where_it_can_be_read() {
    let desk = desk();
    let of = |worker: &Worker| {
        carried(worker)
            .join("work-at-a")
            .join(format!("{SESSION}.db"))
    };
    std::fs::write(of(&desk.a), "2 of a newer harness").unwrap();
    let moves = json!({"agent": key(), "to": "b", "knowing": "copy_unclear"});
    let refused = wait(
        || "it is refused".into(),
        || desk.a.try_owner("move_agent", moves.clone()).err(),
    );
    let refused = format!("{refused:#}");
    assert!(refused.contains("The harness there is newer"), "{refused}");
    assert_eq!(desk.stands().home, None);
    assert!(Desk::writes(&desk.a));

    std::fs::write(of(&desk.a), "1 as this one reads it").unwrap();
    desk.move_to("b");
    desk.settled_at_b();
    let there = std::fs::read_to_string(of(&desk.b)).unwrap();
    assert_eq!(there, "1 as this one reads it");
}

/// What its owner set for it, its team, and what waits for it are at the new place too; its old keys
/// lead there; each list has it once. Deleted by an old key, it goes at both.
#[test]
fn all_of_a_chat_goes_along_and_its_old_keys_lead_there() {
    let desk = desk();
    let folder = desk.a.0.dir.join("manager");
    std::fs::create_dir_all(&folder).unwrap();
    let _manager = desk.a.0.start_agent(&folder, "manager");
    let lead = vendetta_protocol::conversation_key("", "fixture", 0, "", "manager");
    wait(|| "its manager is listed".into(), || live(&desk.a, &lead));
    (desk.a).owner(
        "assign_agents",
        json!({"manager": lead, "members": [key()]}),
    );
    (desk.a).owner("mute_agents", json!({"agents": [key()], "muted": true}));
    (desk.a).owner("keep_agents", json!({"agents": [key()], "kept": true}));
    (desk.a).owner(
        "rename_agent",
        json!({"conversation_key": key(), "name": "Books"}),
    );
    let there = vendetta_protocol::worker_key(&desk.b_id, &key()).unwrap();
    // The entries that `worker` lists of the chat.
    let listed = |worker: &Worker| -> Vec<Value> {
        let listed = worker.owner("list_history", json!({}));
        let entries = listed["entries"].as_array().unwrap().iter();
        let its = entries.filter(|entry| {
            let named = entry["conversation_key"].as_str().unwrap_or_default();
            named.ends_with(key().as_str())
        });
        its.cloned().collect()
    };
    wait(
        || "the coordinator has its name".into(),
        || {
            (listed(&desk.b)
                .iter()
                .any(|entry| entry["title"] == "Books"))
            .then_some(())
        },
    );

    // While it moves it takes messages where it was, and gives none.
    broken(&desk, "folder");
    let says = |worker: &Worker, request: &str| {
        // A listed handle is its connection's alone.
        let entries = worker.call("list_history", json!({}))["entries"].clone();
        let mut entries = entries.as_array().unwrap().iter();
        let its = entries.find(|entry| entry["title"] == "Books").unwrap();
        let id = its["id"].clone();
        let asked = json!({"id": id, "text": format!("Text {request}"), "request": request});
        worker.call("send_message", asked)
    };
    let sent = says(&desk.a, "meanwhile");
    assert_eq!(sent["delivery"], "waiting", "{sent}");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    desk.settled_at_b();
    let state = |worker: &Worker, request: &str| {
        (worker.0).run(|| inbox::find(request).unwrap().map(|message| message.state))
    };
    wait(
        || format!("it is at b: {:?}", state(&desk.b, "meanwhile")),
        || state(&desk.b, "meanwhile").filter(|state| *state != inbox::State::Cancelled),
    );
    wait(
        || format!("it is over at a: {:?}", state(&desk.a, "meanwhile")),
        || (state(&desk.a, "meanwhile") == Some(inbox::State::Cancelled)).then_some(()),
    );

    // Each list has it once, at b, by its earlier key too.
    for (worker, now, before) in [
        (&desk.a, there.clone(), key()),
        (&desk.b, key(), desk.chat.clone()),
    ] {
        let entry = wait(
            || format!("it is listed once: {:?}", listed(worker)),
            || {
                let listed = listed(worker);
                let [entry] = &listed[..] else { return None };
                (entry["conversation_key"] == *now).then(|| entry.clone())
            },
        );
        assert_eq!(entry["title"], "Books", "{entry}");
        let early = entry["early_keys"].to_string();
        assert!(
            early.contains(&before) || early.contains(&desk.chat),
            "{early}"
        );
    }
    let kept = || (desk.b.0).run(|| vendetta_agents::agents::kept::current().contains(&key()));
    assert!(kept(), "it is kept at b");
    wait(
        || "its team and its mute name it at b".into(),
        || {
            let teams = desk.a.owner("teams", json!({})).to_string();
            let muted = listed(&desk.a).iter().all(|entry| entry["muted"] == true);
            (muted && teams.contains(&there)).then_some(())
        },
    );

    // What is said to it goes there, from both.
    says(&desk.a, "after");
    says(&desk.b, "after-b");
    for request in ["after", "after-b"] {
        assert!(state(&desk.b, request).is_some(), "{request}");
        assert_eq!(state(&desk.a, request), None, "{request}");
    }

    let gone = desk
        .a
        .owner("delete_agent", json!({"agent": key(), "exited": true}));
    assert_eq!(gone["deleted"], true, "{gone}");
    let recorded = |worker: &Worker| (worker.0).run(|| history::recorded(&key()).len());
    wait(
        || {
            format!(
                "it goes at both: {} {}",
                recorded(&desk.a),
                recorded(&desk.b)
            )
        },
        || (recorded(&desk.a) + recorded(&desk.b) == 0).then_some(()),
    );
    assert!(listed(&desk.a).is_empty() && listed(&desk.b).is_empty());
}

/// Says `request` to the chat at `worker`, with a file of that computer's: its path as it waits.
fn says_with_a_file(worker: &Worker, request: &str) -> String {
    let file = worker.0.run(|| {
        use std::os::unix::fs::DirBuilderExt;
        let folder = crate::control::methods::media_folder();
        let mut made = std::fs::DirBuilder::new();
        made.recursive(true).mode(0o700).create(&folder).unwrap();
        folder.join(format!("{request}.txt"))
    });
    std::fs::write(&file, request).unwrap();
    let file = file.to_str().unwrap().to_owned();
    let entries = worker.call("list_history", json!({}))["entries"].clone();
    let mut entries = entries.as_array().unwrap().iter();
    let its = entries.find(|entry| entry["conversation_key"] == *key());
    let sent = worker.call(
        "send_message",
        json!({"id": its.unwrap()["id"], "text": format!("See {file}"), "request": request,
            "files": [file]}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");
    waits_with_its_file(worker, request)
}

/// How the message `request` stands at `worker`.
fn at(worker: &Worker, request: &str) -> Option<inbox::Message> {
    worker.0.run(|| inbox::find(request)).unwrap()
}

fn over(worker: &Worker, request: &str) -> bool {
    at(worker, request).is_some_and(|message| message.state == inbox::State::Cancelled)
}

/// `request` waits at `worker` with its one file there, whose words are its name; that file.
fn waits_with_its_file(worker: &Worker, request: &str) -> String {
    let message = wait(
        || format!("{request} came"),
        || at(worker, request).filter(|message| message.state != inbox::State::Cancelled),
    );
    assert_eq!(message.state, inbox::State::Waiting, "{:?}", message.why);
    let [file] = &message.kept.files[..] else {
        panic!("{:?}", message.kept.files)
    };
    assert!(message.text.contains(file.as_str()), "{}", message.text);
    assert_eq!(std::fs::read_to_string(file).unwrap(), request);
    assert!(
        std::path::Path::new(file).starts_with(worker.state()),
        "{file}"
    );
    file.clone()
}

#[test]
fn a_message_handed_on_has_its_file_there() {
    let desk = desk();
    broken(&desk, "folder");
    let file = says_with_a_file(&desk.a, "meanwhile");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    waits_with_its_file(&desk.b, "meanwhile");
    wait(
        || "it is over at a".into(),
        || over(&desk.a, "meanwhile").then_some(()),
    );
    // It goes right after its message is over.
    wait(
        || format!("{file} goes at a"),
        || (!std::path::Path::new(&file).exists()).then_some(()),
    );
}

#[test]
fn a_message_handed_on_comes_back_with_its_chat() {
    let desk = desk_with(None, &[SESSION], false);
    broken(&desk, "folder");
    says_with_a_file(&desk.a, "meanwhile");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = None);
    waits_with_its_file(&desk.b, "meanwhile");
    wait(
        || "it is over at a".into(),
        || over(&desk.a, "meanwhile").then_some(()),
    );
    desk.move_to("a");
    wait(
        || format!("it lives at a again: {:?}", desk.stands()),
        || Desk::writes(&desk.a).then_some(()),
    );
    waits_with_its_file(&desk.a, "meanwhile");
    wait(
        || "it is over at b".into(),
        || over(&desk.b, "meanwhile").then_some(()),
    );
    assert!(!over(&desk.a, "meanwhile"));
}

/// Turn `n` of the group that the chat is a member of.
fn group_turn(n: u64) -> (String, String) {
    let turn = format!("{n:016x}");
    let text = group_prompt::write(&group_prompt::Prompt {
        turn: turn.clone(),
        title: "Launch".into(),
        ..group_prompt::Prompt::default()
    });
    (turn, text)
}

/// What waited for a member stays behind, taken back, and so does its membership; a turn that the
/// other computer gave is found in the transcript that came back, whatever the old row says.
#[test]
fn a_groups_turn_does_not_go_along_and_is_found_where_it_was_given() {
    let desk = desk_with(None, &[SESSION], false);
    let (turn, text) = group_turn(1);
    let of = || inbox::GroupTurn {
        group: "g".into(),
        no: 1,
    };
    let is_member = |worker: &Worker| (worker.0).run(|| group_members::is_in("g", 1, &key()));
    desk.a.0.run(|| {
        let joins = group_members::Membership {
            group: "g".into(),
            no: 1,
            keeper: None,
            place: Place::Own {},
            conversation: key(),
            process: String::new(),
            stopped: None,
        };
        group_members::update(|groups| groups.join(joins)).unwrap();
        let chat = (CARRIED.to_owned(), SESSION.to_owned());
        inbox::accept(&chat, &turn, &text, &inbox::Kept::of_group(of())).unwrap();
    });
    assert!(is_member(&desk.a));
    desk.move_to("b");
    desk.settled_at_b();
    wait(
        || "it is taken back at a".into(),
        || over(&desk.a, &turn).then_some(()),
    );
    assert_eq!(at(&desk.a, &turn).unwrap().why.as_deref(), Some("moved"));
    wait(
        || "it is no member at a".into(),
        || (!is_member(&desk.a)).then_some(()),
    );
    assert!(at(&desk.b, &turn).is_none() && !is_member(&desk.b));

    let transcript = carried(&desk.b)
        .join("work-at-a")
        .join(format!("{SESSION}.jsonl"));
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let given = json!({"type": "message", "id": "given", "timestamp": now,
        "message": {"role": "user", "content": [{"type": "text", "text": text}]}});
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&transcript)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{given}\n").as_bytes()).unwrap();
    desk.move_to("a");
    wait(
        || format!("it lives at a again: {:?}", desk.stands()),
        || Desk::writes(&desk.a).then_some(()),
    );
    let found = wait(
        || "the log has read all that came back".into(),
        || {
            (desk.a.0).run(|| {
                let whole = turns::is_whole(&key());
                let found = turns::find(&turn, &key(), &[]).unwrap();
                whole.then_some(found)
            })
        },
    );
    assert_eq!(found.unwrap().state, inbox::State::Read);
}

/// The queue of the chat at `worker`: each message, how it stands, and whether it is paused.
fn queue(worker: &Worker) -> Vec<(String, inbox::State, bool)> {
    let key = (CARRIED.to_owned(), SESSION.to_owned());
    let queue = worker.0.run(|| inbox::queue(&key)).unwrap();
    let stands = |message: inbox::Message| {
        // It starts no agent.
        assert!(message.kept.starts.is_none(), "{}", message.request);
        let paused = message.kept.after_turn.unwrap().paused;
        (message.request, message.state, paused)
    };
    queue.into_iter().map(stands).collect()
}

/// In its order, and paused or not as it was; what may have arrived stays where it was given.
#[test]
fn the_queue_of_a_chat_goes_along() {
    use inbox::State::{MayHaveArrived, Waiting};
    let desk = desk_with(None, &[SESSION], false);
    let all = |requests: &[&str], paused| -> Vec<_> {
        let one = |request: &&str| (request.to_string(), Waiting, paused);
        requests.iter().map(one).collect()
    };
    // As its owner queues them.
    let kept: inbox::Kept = serde_json::from_value(json!({
        "origin": {"kind": "owner"}, "owners": true, "command": false, "after_turn": {"place": 0},
    }))
    .unwrap();
    desk.a.0.run(|| {
        for request in ["first", "second", "third"] {
            let of = (CARRIED.to_owned(), SESSION.to_owned());
            inbox::accept(&of, request, request, &kept).unwrap();
        }
    });
    let third = at(&desk.a, "third").unwrap();
    desk.a.0.run(|| {
        third.move_to(0).unwrap();
        third.pause_queue(true).unwrap();
    });
    assert_eq!(queue(&desk.a), all(&["third", "first", "second"], true));

    let goes = |from: &Worker, to: &Worker, stays: &[_], comes: &[_]| {
        wait(
            || format!("the queue goes along: {:?}, {:?}", queue(from), queue(to)),
            || (queue(from) == stays && queue(to) == comes).then_some(()),
        );
    };
    desk.move_to("b");
    let there = all(&["third", "first", "second"], true);
    goes(&desk.a, &desk.b, &[], &there);

    desk.b.0.run(|| {
        let third = inbox::find("third").unwrap().unwrap();
        third.pause_queue(false).unwrap();
        assert!(third.hands_on().unwrap());
        let given = inbox::find("third").unwrap().unwrap();
        assert!(given.settle(MayHaveArrived, None).unwrap());
    });
    desk.move_to("a");
    let stays = [("third".to_owned(), MayHaveArrived, false)];
    goes(&desk.b, &desk.a, &stays, &all(&["first", "second"], false));
}

/// The note of what a move put there outlives a restart right after it.
#[test]
fn a_chat_that_moves_on_stays_whole_where_it_is() {
    let desk = desk();
    let c = Worker::with_tmux("c", None, |_| {
        let program = desk._programs.path().join("carried");
        format!("[harnesses.carried]\ncommand = [{program:?}]\n")
    });
    c.0.launcher(false);
    c.join(&desk.coordinator, "c");
    desk.move_to("b");
    desk.settled_at_b();
    c.0.run(|| BREAKS.lock().unwrap().0 = Some("fetched"));
    desk.move_to("c");
    wait(
        || format!("it moves on: {:?}", desk.stands()),
        || (!Desk::writes(&desk.b)).then_some(()),
    );
    desk.b.0.run(|| {
        crate::worker::moves::note_placed(&key()).unwrap();
        crate::worker::moves::remove_left(&Default::default()).unwrap();
    });
    assert_eq!(Desk::found(&desk.b).as_ref(), Some(&desk.transcript));
    desk.move_to("b");
    wait(
        || format!("given up, it lives at b: {:?}", desk.stands()),
        || Desk::writes(&desk.b).then_some(()),
    );
    assert_eq!(Desk::found(&desk.b).as_ref(), Some(&desk.transcript));
}

/// A computer that never had the chat is told nothing of its move.
#[test]
fn a_third_computer_finds_a_chat_that_moved_by_its_earlier_key() {
    use crate::control::methods::Control;
    let desk = desk_with(None, &[SESSION, "two"], true);
    let c = Worker::with_tmux("c", None, |_| String::new());
    c.join(&desk.coordinator, "c");
    desk.move_to("b");
    desk.settled_at_b();
    let of_a = |session: &str| desk.chat.replace(&key(), &key_of(session));
    let (moved, stays) = (of_a(SESSION), of_a("two"));
    for named in [[&moved, &stays], [&stays, &moved]] {
        let keys = [named[0].clone(), named[1].clone(), of_a("never")];
        let held = wait(
            || "the others answer c".into(),
            || {
                c.0.run(|| {
                    let tmux = Some(c.tmux_socket().to_owned());
                    let tmux = vendetta_agents::terminals::terminal::open(tmux).unwrap();
                    let mut control = Control::new(tmux);
                    let live = crate::worker::fleet::live_agents(&mut control);
                    crate::worker::fleet::held(&mut control, &live, &keys)
                })
            },
        );
        assert!(held.contains(&moved) && held.contains(&stays), "{held:?}");
        assert!(!held.contains(&keys[2]), "{held:?}");
    }
    let prompts = c.owner("prompts", json!({"conversation_key": moved}));
    assert!(prompts["prompts"].is_array(), "{prompts}");

    let gone = c.owner("delete_agent", json!({"agent": moved, "exited": true}));
    assert_eq!(gone["deleted"], true, "{gone}");
}

/// `only_moving: true` gives up a move under way, and starts nothing when the chat is already settled or never moved.
#[test]
fn only_moving_gives_up_a_move_without_starting_one_after_settling() {
    let desk = desk();
    // Never moved: begins nothing and answers how it stands.
    let before = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "b", "only_moving": true}),
    );
    assert_eq!(before["computer"], "a", "{before}");
    assert!(before.get("state").is_none(), "{before}");

    // Move to b and let it settle.
    desk.move_to("b");
    desk.settled_at_b();

    // Pressing "Stay on a" just as it settled must not start a new move back to a.
    let after = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "a", "only_moving": true}),
    );
    assert_eq!(after["computer"], "b", "{after}");
    assert_eq!(after["state"], "settled", "{after}");
}

/// A live `carried` agent running on `desk.a` in its tmux server, controllable via its hook record.
struct LiveCarried {
    pid: u32,
    start: String,
    session: String,
    cwd: String,
    record: PathBuf,
}

impl LiveCarried {
    fn start(desk: &Desk, state: &str, background: Value) -> Self {
        Self::start_for(desk, SESSION, state, background, false)
    }

    fn start_for(
        desk: &Desk,
        session: &str,
        state: &str,
        background: Value,
        bridged: bool,
    ) -> Self {
        let conv = key_of(session);
        let exe = desk
            ._programs
            .path()
            .join(format!("carried-agent-{session}"));
        let pid_file = desk
            ._programs
            .path()
            .join(format!("carried-agent-{session}.pid"));
        let sock_spec = desk
            ._programs
            .path()
            .join(format!("carried-agent-{session}.sockpath"));
        let ready_file = desk
            ._programs
            .path()
            .join(format!("carried-agent-{session}.ready"));
        let _ = std::fs::remove_file(&pid_file);
        let _ = std::fs::remove_file(&sock_spec);
        let _ = std::fs::remove_file(&ready_file);
        let script = if bridged {
            format!(
                r#"#!/usr/bin/env python3
import json, os, signal, socket, sys, time
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
open({:?}, 'w').write(str(os.getpid()))
while not os.path.exists({:?}):
    time.sleep(0.02)
path = open({:?}).read().strip()
os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
if os.path.exists(path):
    os.unlink(path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(path)
os.chmod(path, 0o600)
srv.listen(8)
open({:?}, 'w').write('ok')
held = {{'cmd-held-now'}}
while True:
    conn, _ = srv.accept()
    data = b''
    while not data.endswith(b'\n'):
        chunk = conn.recv(4096)
        if not chunk:
            break
        data += chunk
    if data:
        req = json.loads(data.decode())
        op = req.get('op')
        if op == 'withdraw':
            held.discard(req.get('prompt'))
        resp = {{'v': 1, 'identity': req['identity'], 'ok': True, 'images_supported': False}}
        if op == 'withdraw':
            resp['submitted'] = True
        if op == 'inspect':
            resp['deliveries'] = [{{'id': i, 'state': 'waiting'}} for i in sorted(held)]
        conn.sendall((json.dumps(resp) + '\n').encode())
    conn.close()
"#,
                pid_file.to_str().unwrap(),
                sock_spec.to_str().unwrap(),
                sock_spec.to_str().unwrap(),
                ready_file.to_str().unwrap(),
            )
        } else {
            format!(
                "#!/usr/bin/env python3\nimport os, signal, sys, time\n\
                 signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))\n\
                 open({:?}, 'w').write(str(os.getpid()))\n\
                 while True:\n    time.sleep(0.5)\n",
                pid_file.to_str().unwrap()
            )
        };
        std::fs::write(&exe, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cwd = desk.a.0.run(|| history::recorded(&conv).remove(0).cwd);
        let tmux = desk.a.tmux_socket().to_path_buf();
        let xdg_state = desk
            .a
            .0
            .run(|| vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME").unwrap());
        let state_env = format!("XDG_STATE_HOME={}", xdg_state.to_string_lossy());
        let out = desk.a.0.run(|| {
            vendetta_instance::command("tmux")
                .arg("-S")
                .arg(&tmux)
                .args(["new-session", "-d", "-c", &cwd, "-e", &state_env])
                .arg(&exe)
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .output()
                .unwrap()
        });
        assert!(
            out.status.success(),
            "tmux new-session failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let pid: u32 = wait(
            || "carried process wrote its pid".into(),
            || std::fs::read_to_string(&pid_file).ok()?.trim().parse().ok(),
        );
        let start = wait(
            || "carried process started".into(),
            || {
                let s = vendetta_protocol_rt::process::process_start(pid);
                (!s.is_empty()).then_some(s)
            },
        );
        if bridged {
            let dir = desk
                .a
                .0
                .run(vendetta_agents::agents::interactive::directory)
                .unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            let sock = dir.join(format!("{CARRIED}-{pid}-{start}.sock"));
            std::fs::write(&sock_spec, sock.to_string_lossy().as_bytes()).unwrap();
            wait(
                || "bridged carried process bound its socket".into(),
                || std::fs::metadata(&ready_file).ok().map(|_| ()),
            );
        }
        let hooks = desk.a.0.run(vendetta_agents::agents::hooks::directory);
        std::fs::create_dir_all(&hooks).unwrap();
        let record = hooks.join(format!("{pid}.json"));
        let agent = Self {
            pid,
            start,
            session: session.to_owned(),
            cwd,
            record,
        };
        agent.set(state, background);
        wait(|| "carried agent is listed".into(), || live(&desk.a, &conv));
        agent
    }

    fn set(&self, state: &str, background: Value) {
        self.set_with(state, background, None);
    }

    fn set_with(&self, state: &str, background: Value, compacting_ms: Option<i64>) {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let body = json!({
            "provider": CARRIED,
            "pid": self.pid,
            "process_start": self.start,
            "session_id": self.session,
            "cwd": self.cwd,
            "state": state,
            "detail": "Carried fixture",
            "updated_ms": now_ms,
            "background": background,
            "compacting_ms": compacting_ms,
        });
        let tmp = self.record.with_extension("tmp");
        std::fs::write(&tmp, body.to_string()).unwrap();
        std::fs::rename(&tmp, &self.record).unwrap();
    }

    /// Has its tmux pane be one that Vendetta started, not one opened by hand.
    fn managed(&self, desk: &Desk) {
        let tmux = |args: &[&str]| {
            let done = vendetta_instance::command("tmux")
                .arg("-S")
                .arg(desk.a.tmux_socket())
                .args(args)
                .env_remove("TMUX")
                .output()
                .unwrap();
            assert!(done.status.success(), "{args:?}: {done:?}");
            String::from_utf8(done.stdout).unwrap()
        };
        let panes = tmux(&["list-panes", "-a", "-F", "#{pane_pid} #{pane_id}"]);
        let its = format!("{} ", self.pid);
        let pane = panes.lines().find_map(|pane| pane.strip_prefix(&its));
        let pane = pane.unwrap();
        let owner = "v1-00000000-0000-4000-8000-000000000000";
        let launch = json!({"owner": owner, "project": "Work", "pid": self.pid,
            "start": self.start});
        let launch = launch.to_string();
        tmux(&["set-option", "-w", "-t", pane, "@vendetta_agents", owner]);
        tmux(&["set-option", "-p", "-t", pane, "@vendetta_launch", &launch]);
    }

    fn exited(&self, desk: &Desk) -> bool {
        desk.a
            .0
            .run(|| history::process_exited(self.pid, &self.start))
    }

    fn stop(&mut self) {
        unsafe {
            libc::kill(self.pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

impl Drop for LiveCarried {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An idle running agent is stopped by its worker and moved to the other computer in one step.
#[test]
fn an_idle_agent_is_stopped_and_moved_in_one_step() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    let moved = desk.move_to("b");
    assert!(
        matches!(moved["state"].as_str(), Some("waiting" | "moving")),
        "{moved}"
    );
    desk.settled_at_b();
    assert!(agent.exited(&desk), "idle agent was stopped before moving");
}

/// An agent that stayed at a, as while its worker was off, would write on in the file that comes back
/// there. One opened by hand or at work is only told of, before anything is stopped at b; one of
/// Vendetta's own that rests is ended.
#[test]
fn a_chat_does_not_come_back_under_an_agent_that_stayed() {
    let desk = desk_with(None, &[SESSION], false);
    let file = format!("work-at-a/{SESSION}.db");
    std::fs::write(carried(&desk.a).join(file), "1 as this one reads it").unwrap();
    desk.move_to("b");
    desk.settled_at_b();
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    let refused = |why: &str| {
        let back = json!({"agent": key(), "to": "a", "knowing": "copy_unclear"});
        let said = Mutex::new(String::new());
        wait(
            || format!("not {why:?}: {}", said.lock().unwrap()),
            || {
                let error = desk.a.try_owner("move_agent", back.clone());
                let error = format!("{:#}", error.expect_err("it moves under the agent"));
                let is = error.contains(why) && error.contains("chat_runs: ");
                *said.lock().unwrap() = error;
                is.then_some(())
            },
        );
        let said = said.into_inner().unwrap();
        assert!(said.contains("vendetta agent close "), "{said}");
        assert!(!agent.exited(&desk), "it is not ended");
        let home = desk.stands().home.unwrap();
        assert_eq!(
            (home.home, home.state),
            (desk.b_id.clone(), HomeState::Settled)
        );
        assert!(Desk::writes(&desk.b));
    };
    refused("is open in a terminal on a");
    agent.managed(&desk);
    agent.set("running", json!([]));
    refused("still works on a");
    agent.set("idle", json!([]));
    desk.move_to("a");
    settled_at_a(&desk);
    assert!(agent.exited(&desk), "the outdated agent is ended");
}

/// Its computer is asked again as the files are put there, for one opened since: the move waits, says
/// why, and goes on.
#[test]
fn a_chat_waits_to_come_back_until_an_agent_by_hand_is_closed() {
    let desk = desk_with(None, &[SESSION], false);
    desk.move_to("b");
    desk.settled_at_b();
    desk.a.0.run(|| BREAKS.lock().unwrap().0 = Some("fetched"));
    desk.move_to("a");
    let says = |why: &str| {
        wait(
            || format!("it says why, {why}: {:?}", desk.stands()),
            || {
                desk.stands()
                    .trouble
                    .filter(|trouble| trouble.contains(why))
            },
        )
    };
    says("fetched");
    let mut agent = LiveCarried::start(&desk, "idle", json!([]));
    desk.a.0.run(|| BREAKS.lock().unwrap().0 = None);
    says("is open in a terminal on a");
    assert!(!agent.exited(&desk) && !Desk::writes(&desk.a));
    agent.stop();
    settled_at_a(&desk);
}

fn settled_at_a(desk: &Desk) {
    wait(
        || format!("it lives at a: {:?}", desk.stands()),
        || {
            let home = desk.stands().home?;
            let there = home.home != desk.b_id && home.state == HomeState::Settled;
            (there && Desk::writes(&desk.a) && !Desk::writes(&desk.b)).then_some(())
        },
    );
}

/// An agent in a turn takes the move as `waiting`, holds messages sent meanwhile, and once the
/// turn ends stops the agent, moves it, and hands the message on.
#[test]
fn a_working_agent_waits_for_its_turn_to_end_then_moves() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");
    assert_eq!(moved["waiting"], "turn", "{moved}");
    assert!(
        !agent.exited(&desk),
        "working agent stays running while waiting"
    );

    // Asking how it stands reports the same waiting state.
    let status = desk.a.owner("move_agent", json!({"agent": key()}));
    assert_eq!(status["state"], "waiting", "{status}");
    assert_eq!(status["waiting"], "turn", "{status}");
    assert_eq!(status["computer"], "b", "{status}");

    // A message sent meanwhile waits on a and is handed on once settled at b.
    let entries = desk.a.call("list_agents", json!({}))["agents"].clone();
    let its = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["conversation_key"] == key())
        .unwrap();
    let sent = desk.a.call(
        "send_message",
        json!({"id": its["id"], "text": "after move", "request": "while-waiting"}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");

    // End the turn -> a stops the agent, advances to moving, and b settles.
    agent.set("idle", json!([]));
    desk.settled_at_b();
    assert!(agent.exited(&desk), "agent was stopped once turn ended");
    wait(
        || "message sent while waiting arrived at b".into(),
        || at(&desk.b, "while-waiting").filter(|m| m.state != inbox::State::Cancelled),
    );
}

/// `--now` (`stop: "now"`) stops a working turn immediately and moves in one step.
#[test]
fn a_move_now_stops_a_working_turn_and_moves_at_once() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "b", "knowing": "copy_unclear", "stop": "now"}),
    );
    assert!(
        matches!(moved["state"].as_str(), Some("waiting" | "moving")),
        "{moved}"
    );
    desk.settled_at_b();
    assert!(
        agent.exited(&desk),
        "working agent was stopped immediately by stop=now"
    );
}

/// Background work running after a turn counts as working: the move waits for it and says so.
#[test]
fn background_work_counts_as_working_and_the_move_waits_for_it() {
    let desk = desk();
    let bg = json!([{"id": "job-1", "kind": "agent", "serving": false, "commands": []}]);
    let agent = LiveCarried::start(&desk, "idle", bg);
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");
    assert_eq!(moved["waiting"], "background", "{moved}");
    assert!(
        !agent.exited(&desk),
        "agent with background work stays running"
    );

    // Once background work finishes, the agent is stopped and the move goes through.
    agent.set("idle", json!([]));
    desk.settled_at_b();
    assert!(agent.exited(&desk));
}

/// A waiting move survives a restart of the worker it runs on, and completes once the turn ends.
#[test]
fn a_waiting_move_survives_worker_restart() {
    let mut desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    let next = desk.a.0.leave(&[]).unwrap();
    desk.a.0.come_back(next).unwrap();
    let status = wait(
        || "a reports waiting after restart".into(),
        || {
            let s = desk
                .a
                .try_owner("move_agent", json!({"agent": key()}))
                .ok()?;
            (s["state"] == "waiting").then_some(s)
        },
    );
    assert_eq!(status["computer"], "b", "{status}");
    assert!(!agent.exited(&desk));

    agent.set("idle", json!([]));
    desk.settled_at_b();
    assert!(agent.exited(&desk));
}

/// Giving up a waiting move leaves the agent running untouched as if nothing had been.
#[test]
fn a_waiting_move_can_be_given_up_leaving_the_agent_running() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    let stayed = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "a", "only_moving": true}),
    );
    assert_eq!(stayed["state"], "settled", "{stayed}");
    assert_eq!(stayed["computer"], "a", "{stayed}");
    assert!(!agent.exited(&desk), "agent stays running after give-up");
    wait(
        || "a writes again after give-up".into(),
        || Desk::writes(&desk.a).then_some(()),
    );
    // Turning idle now does NOT stop or move the agent.
    agent.set("idle", json!([]));
    wait(
        || "a lists the agent as idle after give-up".into(),
        || {
            let agents = desk.a.call("list_agents", json!({}))["agents"].clone();
            agents
                .as_array()?
                .iter()
                .find(|e| e["conversation_key"] == key() && e["state"] == "idle")
                .map(|_| ())
        },
    );
    assert!(
        !agent.exited(&desk),
        "agent stays running when idle after give-up"
    );
    assert_eq!(
        desk.stands().home.map(|h| h.state),
        Some(HomeState::Settled)
    );
}

/// If the target computer is away when the turn ends, the source worker stops the agent and
/// advances to `moving`; when the target comes back, it settles there.
#[test]
fn a_waiting_move_advances_when_the_other_computer_is_away() {
    let mut desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    let next_b = desk.b.0.leave(&[]).unwrap();
    agent.set("idle", json!([]));
    wait(
        || format!("it advances to moving while b is away: {:?}", desk.stands()),
        || {
            let home = desk.stands().home?;
            (home.state == HomeState::Moving && home.home == desk.b_id).then_some(())
        },
    );
    assert!(agent.exited(&desk));

    desk.b.0.come_back(next_b).unwrap();
    desk.settled_at_b();
}

/// Two moves at once while waiting: the second to a different computer is refused.
#[test]
fn two_moves_at_once_while_waiting_refuses_the_second() {
    let desk = desk();
    let c = Worker::with_tmux("c", None, |_| String::new());
    c.0.launcher(false);
    c.join(&desk.coordinator, "c");
    let _agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    let second = desk
        .a
        .try_owner(
            "move_agent",
            json!({"agent": key(), "to": "c", "knowing": "copy_unclear"}),
        )
        .unwrap_err();
    assert!(
        format!("{second:#}").contains("chat_moved: "),
        "expected chat_moved, got {second:#}"
    );
}

/// An agent that exits by itself while waiting advances the move and settles on the target.
#[test]
fn an_agent_that_exits_by_itself_while_waiting_moves_on() {
    let desk = desk();
    let mut agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    agent.stop();
    desk.settled_at_b();
}

/// A queued ("after this turn") message on an idle chat is not taken back by the stop for a move
/// and arrives once on the new computer.
#[test]
fn a_queued_message_on_an_idle_chat_survives_the_move() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    let sent = desk.a.owner(
        "send_message",
        json!({"id": key(), "text": "queued on idle", "request": "queued-idle", "after_turn": true}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");

    desk.move_to("b");
    desk.settled_at_b();
    assert!(agent.exited(&desk));
    wait(
        || "queued message on idle chat arrived at b".into(),
        || at(&desk.b, "queued-idle").filter(|m| m.state != inbox::State::Cancelled),
    );
}

/// A queued ("after this turn") message on a working chat moved with `--now` is not taken back
/// and arrives once on the new computer.
#[test]
fn a_queued_message_on_a_working_chat_survives_move_now() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let sent = desk.a.owner(
        "send_message",
        json!({"id": key(), "text": "queued on turn", "request": "queued-now", "after_turn": true}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");

    desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "b", "knowing": "copy_unclear", "stop": "now"}),
    );
    desk.settled_at_b();
    assert!(agent.exited(&desk));
    wait(
        || "queued message with --now arrived at b".into(),
        || at(&desk.b, "queued-now").filter(|m| m.state != inbox::State::Cancelled),
    );
}

/// A message sent between the stop on the old computer and the end of the move does not resume the
/// agent on the old computer and arrives once on the new computer.
#[test]
fn a_message_sent_between_stop_and_settle_arrives_once_on_the_new_computer() {
    let mut desk = desk();
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    // The move stops the agent on a and stays `moving`: b breaks off, and goes off then.
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = Some("fetched"));
    desk.move_to("b");
    wait(
        || format!("a stopped agent and entered moving: {:?}", desk.stands()),
        || {
            let home = desk.stands().home?;
            (home.state == HomeState::Moving && home.home == desk.b_id && agent.exited(&desk))
                .then_some(())
        },
    );
    // Else a mover of the b that goes off holds what it fetches from the one that comes back.
    wait(
        || format!("b breaks off: {:?}", desk.stands()),
        || {
            let reached = desk
                .b
                .0
                .run(|| BREAKS.lock().unwrap().1.contains(&"fetched"));
            reached.then_some(())
        },
    );

    let next_b = desk.b.0.leave(&[]).unwrap();
    // Send a message while stopped and moving: must wait on a, never resume on a.
    let entries = desk.a.call("list_history", json!({}))["entries"].clone();
    let its = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["conversation_key"] == key())
        .unwrap();
    let sent = desk.a.call(
        "send_message",
        json!({"id": its["id"], "text": "between stop and settle", "request": "between-stop-settle"}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");
    assert!(
        live(&desk.a, &key()).is_none(),
        "agent must not resume on a while moving"
    );

    // Bring b back: move settles and message arrives once on b.
    desk.b.0.come_back(next_b).unwrap();
    desk.settled_at_b();
    let arrived = wait(
        || "message sent between stop and settle arrived at b".into(),
        || at(&desk.b, "between-stop-settle").filter(|m| m.state != inbox::State::Cancelled),
    );
    assert_eq!(arrived.request, "between-stop-settle");
}

/// An agent in `unknown` state waits under `when_done` instead of being stopped; once it becomes
/// clearly idle, it stops and moves.
#[test]
fn an_unknown_state_agent_waits_for_when_done_until_idle() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "unknown", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");
    wait(
        || format!("a reports waiting on unknown agent: {:?}", desk.stands()),
        || {
            let s = desk.stands();
            (s.home
                .as_ref()
                .is_some_and(|h| h.state == HomeState::Waiting)
                && s.waiting == Some(vendetta_protocol::rpc::homes::MoveWaiting::Turn))
            .then_some(())
        },
    );
    assert!(
        !agent.exited(&desk),
        "unknown-state agent must wait under when_done"
    );

    agent.set("idle", json!([]));
    desk.settled_at_b();
    assert!(agent.exited(&desk));
}

/// When `home_ready` is refused with `copy_lacks` after the agent stopped, `waiting` is cleared,
/// `trouble` reports the refusal, and passing `--knowing` on the waiting move completes it.
#[test]
fn a_waiting_move_refused_for_copy_lacks_after_stop_completes_with_knowing() {
    // The held back file never comes, and three tries each wait it out.
    timers(&[("CHAT_MOVES_COPY_WAIT", "20")]);
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    // Start moving without `knowing`.
    let moved = desk
        .a
        .owner("move_agent", json!({"agent": key(), "to": "b"}));
    assert_eq!(moved["state"], "waiting", "{moved}");
    assert_eq!(moved["waiting"], "turn", "{moved}");

    // Hold back session-file uploads on `a` and add a new session file so `home_ready` hits
    // `copy_lacks` (works as root too).
    desk.a.0.instance.set_var("VENDETTA_TEST_HOLD_FILES", "1");
    let unread = carried(&desk.a)
        .join("work-at-a")
        .join(SESSION)
        .join("unread.txt");
    std::fs::write(&unread, "held back from copy").unwrap();

    // Turn ends: agent stops, `home_ready` refuses `copy_lacks`, `waiting` clears and `trouble` shows.
    agent.set("idle", json!([]));
    wait(
        || format!("trouble recorded and waiting cleared: {:?}", desk.stands()),
        || {
            let s = desk.stands();
            let home = s.home?;
            (home.state == HomeState::Waiting
                && s.waiting.is_none()
                && s.trouble
                    .as_deref()
                    .is_some_and(|t| t.contains("copy_lacks:"))
                && agent.exited(&desk))
            .then_some(())
        },
    );

    // Supplying `--knowing copy_lacks` on the waiting move clears trouble and completes the move.
    desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "b", "knowing": "copy_lacks"}),
    );
    desk.settled_at_b();
}

/// Point 1: a chat not yet in the message log (during the 30 s `early` window after start) is read
/// and its files queued immediately by `sync_now(conversation)` so the move settles.
#[test]
fn a_chat_not_yet_in_the_log_syncs_and_moves_during_early_window() {
    let mut desk = desk();
    // Restart `a` with a 60 s `MESSAGE_LOG_FIRST` window so `Keeper::early` is active.
    let next = desk.a.0.leave(&[]).unwrap();
    next.set_var("VENDETTA_TEST_MESSAGE_LOG_FIRST_MS", "60000");
    desk.a.0.come_back(next).unwrap();
    wait(
        || "a is linked again".into(),
        || desk.a.try_owner("move_agent", json!({"agent": key()})).ok(),
    );

    // Create a brand-new `carried` chat on `a` that is not in `message-log` yet.
    let fresh_session = "fresh-early";
    let fresh_key = key_of(fresh_session);
    let folder = carried(&desk.a).join("work-at-a");
    let file = folder.join(format!("{fresh_session}.jsonl"));
    let cwd = desk.a.0.run(|| history::recorded(&key()).remove(0).cwd);
    let header = json!({"type": "session", "id": fresh_session, "cwd": cwd});
    std::fs::write(&file, format!("{header}\n{SAID}")).unwrap();
    desk.a.0.run(|| {
        history::note_moved(&fresh_key, fresh_session, ("", &cwd), &file).unwrap();
    });
    // Start a live idle agent for `fresh-early` and move it while `early` is still active.
    let exe = desk._programs.path().join("carried-early");
    let pid_file = desk._programs.path().join("carried-early.pid");
    let _ = std::fs::remove_file(&pid_file);
    std::fs::write(
        &exe,
        format!(
            "#!/usr/bin/env python3\nimport os, signal, sys, time\n\
             signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))\n\
             open({:?}, 'w').write(str(os.getpid()))\n\
             while True:\n    time.sleep(0.5)\n",
            pid_file.to_str().unwrap()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tmux = desk.a.tmux_socket().to_path_buf();
    let xdg_state = desk
        .a
        .0
        .run(|| vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME").unwrap());
    let state_env = format!("XDG_STATE_HOME={}", xdg_state.to_string_lossy());
    let out = desk.a.0.run(|| {
        vendetta_instance::command("tmux")
            .arg("-S")
            .arg(&tmux)
            .args(["new-session", "-d", "-c", &cwd, "-e", &state_env])
            .arg(&exe)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    });
    assert!(out.status.success());
    let pid: u32 = wait(
        || "fresh-early pid".into(),
        || std::fs::read_to_string(&pid_file).ok()?.trim().parse().ok(),
    );
    let start = wait(
        || "fresh-early start".into(),
        || {
            let s = vendetta_protocol_rt::process::process_start(pid);
            (!s.is_empty()).then_some(s)
        },
    );
    let hooks = desk.a.0.run(vendetta_agents::agents::hooks::directory);
    let record = hooks.join(format!("{pid}.json"));
    let body = json!({
        "provider": CARRIED,
        "pid": pid,
        "process_start": start,
        "session_id": fresh_session,
        "cwd": cwd,
        "state": "idle",
        "detail": "Carried early fixture",
        "updated_ms": chrono::Utc::now().timestamp_millis(),
        "background": [],
    });
    std::fs::write(&record, body.to_string()).unwrap();
    wait(|| "fresh-early listed".into(), || live(&desk.a, &fresh_key));

    let moved = desk.a.owner(
        "move_agent",
        json!({"agent": fresh_key, "to": "b", "project": "chats", "knowing": "copy_unclear"}),
    );
    assert!(
        matches!(moved["state"].as_str(), Some("waiting" | "moving")),
        "{moved}"
    );
    wait(
        || "fresh-early settled at b during early window".into(),
        || {
            let s = desk
                .a
                .try_owner("move_agent", json!({"agent": fresh_key}))
                .ok()?;
            (s["state"] == "settled" && s["computer"] == "b").then_some(())
        },
    );
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
}

/// Point 2: `copy_lacks:` is not a permanent refusal — once the slow upload finishes, the move
/// retries on its own and settles without needing `--knowing`.
#[test]
fn copy_lacks_retries_and_settles_once_upload_finishes() {
    timers(&[("CHAT_MOVES_COPY_WAIT", "200")]);
    let desk = desk();
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk
        .a
        .owner("move_agent", json!({"agent": key(), "to": "b"}));
    assert_eq!(moved["state"], "waiting", "{moved}");

    // Hold back session-file uploads on `a` so the first `home_ready` hits `copy_lacks:`
    // (works as root too).
    desk.a.0.instance.set_var("VENDETTA_TEST_HOLD_FILES", "1");
    let unread = carried(&desk.a)
        .join("work-at-a")
        .join(SESSION)
        .join("slow.txt");
    std::fs::write(&unread, "slow upload").unwrap();

    agent.set("idle", json!([]));
    wait(
        || format!("stopped and hit copy_lacks: {:?}", desk.stands()),
        || {
            let s = desk.stands();
            let home = s.home?;
            (home.state == HomeState::Waiting && s.waiting.is_none() && agent.exited(&desk))
                .then_some(())
        },
    );

    // Release the upload: without passing `--knowing`, the worker retries and settles on `b`.
    desk.a.0.instance.remove_var("VENDETTA_TEST_HOLD_FILES");
    desk.settled_at_b();
}

/// `copy_unclear:` is not a permanent refusal — when the files are already copied and only the
/// home's `log_session_looked` word arrives late, the move retries and settles without `--knowing`.
#[test]
fn copy_unclear_retries_and_settles_once_look_finishes() {
    timers(&[("CHAT_MOVES_COPY_WAIT", "200")]);
    let desk = desk();
    let a_id = desk.a.0.run(vendetta_base::enrollment::worker_id).unwrap();

    // Hold only `log_session_looked` on `a` so the new chat's file is copied while `left_out`
    // remains `None` (`Standing::Unclear`).
    desk.a
        .0
        .instance
        .set_var("VENDETTA_TEST_HOLD_FILES", "looked");
    let fresh_session = "late-look";
    let fresh_key = key_of(fresh_session);
    let folder = carried(&desk.a).join("work-at-a");
    let file = folder.join(format!("{fresh_session}.jsonl"));
    let cwd = desk.a.0.run(|| history::recorded(&key()).remove(0).cwd);
    let header = json!({"type": "session", "id": fresh_session, "cwd": cwd});
    let transcript = format!("{header}\n{SAID}");
    std::fs::write(&file, &transcript).unwrap();
    desk.a.0.run(|| {
        history::note_moved(&fresh_key, fresh_session, ("", &cwd), &file).unwrap();
    });

    let agent = LiveCarried::start_for(&desk, fresh_session, "running", json!([]), false);
    wait(
        || "late-look file is copied while look is held".into(),
        || {
            let copied = super::message_logs::Copies(&desk.coordinator).sessions(&a_id)?;
            copied
                .iter()
                .any(|bytes| bytes == transcript.as_bytes())
                .then_some(())
        },
    );

    let moved = desk.a.owner(
        "move_agent",
        json!({"agent": fresh_key, "to": "b", "project": "chats"}),
    );
    assert_eq!(moved["state"], "waiting", "{moved}");

    let fresh_chat = vendetta_protocol::worker_key(&a_id, &fresh_key).unwrap();
    let stands = || -> HomeStands {
        let raw = ask(&desk.a, "home_stands", json!({"chat": fresh_chat})).unwrap();
        serde_json::from_value(raw).unwrap()
    };
    agent.set("idle", json!([]));
    wait(
        || format!("stopped and hit copy_unclear: {:?}", stands()),
        || {
            let s = stands();
            let home = s.home?;
            (home.state == HomeState::Waiting && s.waiting.is_none() && agent.exited(&desk))
                .then_some(())
        },
    );

    // Release `log_session_looked`: without passing `--knowing`, the worker retries and settles on `b`.
    desk.a.0.instance.remove_var("VENDETTA_TEST_HOLD_FILES");
    wait(
        || format!("late-look settled at b: {:?}", stands()),
        || {
            let home = stands().home?;
            (home.home == desk.b_id && home.state == HomeState::Settled).then_some(())
        },
    );
}

/// Point 3: a message sent while a running chat is `Waiting` gets `starts` so if the move is given
/// up after the agent stops, the message resumes the agent on its original computer.
#[test]
fn a_message_sent_while_waiting_starts_agent_when_given_up_after_stop() {
    let desk = desk_with(None, &[SESSION], false);
    let agent = LiveCarried::start(&desk, "running", json!([]));
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");

    // Send a message while the running agent is `Waiting` to leave.
    let entries = desk.a.call("list_agents", json!({}))["agents"].clone();
    let its = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["conversation_key"] == key())
        .unwrap();
    let sent = desk.a.call(
        "send_message",
        json!({"id": its["id"], "text": "resume after give-up", "request": "waiting-giveup"}),
    );
    assert_eq!(sent["delivery"], "waiting", "{sent}");

    // Take `b` offline so the move stops `a` and pauses in `Moving`, then give up back to `a`.
    let _next_b = desk.b.0.leave(&[]).unwrap();
    agent.set("idle", json!([]));
    wait(
        || format!("a stopped agent and entered moving: {:?}", desk.stands()),
        || {
            let home = desk.stands().home?;
            (home.state == HomeState::Moving && agent.exited(&desk)).then_some(())
        },
    );
    let stayed = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "a", "only_moving": true}),
    );
    assert_eq!(stayed["state"], "settled", "{stayed}");

    // The message sent while waiting must resume the agent on `a`.
    wait(
        || {
            format!(
                "a resumed agent for waiting-giveup: {:?}",
                at(&desk.a, "waiting-giveup").map(|m| m.state)
            )
        },
        || {
            let started = std::fs::read_to_string(&desk.starts).ok()?;
            started.ends_with('\n').then_some(started)
        },
    );
}

/// Point 5: a compacting agent (even with `state: "idle"`) waits under `when_done` until
/// compaction ends, then stops and moves.
#[test]
fn a_compacting_agent_waits_for_when_done_until_idle() {
    let desk = desk();
    let agent = LiveCarried::start(&desk, "idle", json!([]));
    agent.set_with("idle", json!([]), Some(1));
    wait(
        || "a lists the agent as compacting".into(),
        || {
            let agents = desk.a.call("list_agents", json!({}))["agents"].clone();
            agents
                .as_array()?
                .iter()
                .find(|e| e["conversation_key"] == key() && !e["compacting_ms"].is_null())
                .map(|_| ())
        },
    );
    let moved = desk.move_to("b");
    assert_eq!(moved["state"], "waiting", "{moved}");
    wait(
        || format!("a reports waiting on compacting agent: {:?}", desk.stands()),
        || {
            let s = desk.stands();
            (s.home
                .as_ref()
                .is_some_and(|h| h.state == HomeState::Waiting)
                && s.waiting == Some(vendetta_protocol::rpc::homes::MoveWaiting::Turn))
            .then_some(())
        },
    );
    assert!(
        !agent.exited(&desk),
        "compacting agent must wait under when_done"
    );

    agent.set_with("idle", json!([]), None);
    desk.settled_at_b();
    assert!(agent.exited(&desk));
}

/// A prompt held in memory alone by the bridge when `--now` stops the agent is withdrawn, saved
/// into the inbox, and arrives once on the other computer.
#[test]
fn a_prompt_held_by_the_bridge_at_now_arrives_once_on_the_other_computer() {
    use vendetta_agents::agents::prompts::{Delivery, Origin, Target, Watch};
    let desk = desk();
    let agent = LiveCarried::start_for(&desk, SESSION, "running", json!([]), true);
    let target = Target {
        boot: vendetta_ui_common::process::boot_id().to_owned(),
        provider: CARRIED.parse().unwrap(),
        pid: agent.pid,
        start: agent.start.clone(),
        session_id: SESSION.to_owned(),
        conversation_key: key(),
    };
    desk.a.0.run(|| {
        let prompts = vendetta_agents::agents::prompts::installed().unwrap();
        prompts.lock().unwrap().track(
            target,
            Some(Delivery::Waiting),
            Some(Watch::Bridge {
                command: "cmd-held-now".into(),
            }),
            Origin::owner(),
            "held-by-bridge-word",
            chrono::Utc::now().timestamp_millis(),
        );
    });
    let moved = desk.a.owner(
        "move_agent",
        json!({"agent": key(), "to": "b", "stop": "now"}),
    );
    assert_eq!(moved["state"], "waiting", "{moved}");
    desk.settled_at_b();
    assert!(agent.exited(&desk));

    let texts = wait(
        || {
            let a_msgs: Vec<_> = desk
                .a
                .0
                .run(|| inbox::unsettled().unwrap())
                .into_iter()
                .map(|m| (m.text, m.state))
                .collect();
            let b_msgs: Vec<_> = desk
                .b
                .0
                .run(|| inbox::unsettled().unwrap())
                .into_iter()
                .map(|m| (m.text, m.state))
                .collect();
            let a_prompts: Vec<_> = desk.a.0.run(|| {
                vendetta_agents::agents::prompts::installed()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .list()
                    .into_iter()
                    .map(|p| (p.prompt, p.delivery))
                    .collect()
            });
            format!(
                "held prompt arrived at b (a={a_msgs:?}, b={b_msgs:?}, a_prompts={a_prompts:?})"
            )
        },
        || {
            let messages = desk.b.0.run(|| inbox::unsettled().unwrap());
            let matched: Vec<_> = messages
                .into_iter()
                .filter(|m| m.conversation_key() == key() && m.text == "held-by-bridge-word")
                .collect();
            (!matched.is_empty()).then_some(matched)
        },
    );
    assert_eq!(texts.len(), 1, "prompt must arrive once on b");
}

/// Two chats permanently refused at the same time stay stalled and do not wake each other in a loop.
#[test]
fn two_chats_refused_for_good_at_once_stop_retrying() {
    let desk = desk_with(None, &[SESSION, "two"], false);
    let key1 = key_of(SESSION);
    let key2 = key_of("two");
    let a1 = LiveCarried::start_for(&desk, SESSION, "running", json!([]), false);
    let a2 = LiveCarried::start_for(&desk, "two", "running", json!([]), false);

    let m1 = desk
        .a
        .owner("move_agent", json!({"agent": key1, "to": "b"}));
    let m2 = desk
        .a
        .owner("move_agent", json!({"agent": key2, "to": "b"}));
    assert_eq!(m1["state"], "waiting", "{m1}");
    assert_eq!(m2["state"], "waiting", "{m2}");

    // Mark both chats declared on `a` after they entered `Waiting` so `chat_stands_local`
    // permanently refuses both at the same time once their turns end.
    let declared = json!({
        "agents": [
            {"folder": "/tmp/p", "id": "one", "provider": CARRIED, "cwd": "/tmp/p", "conversation_key": key1, "spec": {}},
            {"folder": "/tmp/p", "id": "two", "provider": CARRIED, "cwd": "/tmp/p", "conversation_key": key2, "spec": {}}
        ]
    });
    // Put there whole, and held: no such project is trusted, so `a` would soon take them for undeclared.
    let _held = desk.a.0.run(|| {
        let folder = vendetta_agents::agents::bindings::directory();
        let lock = vendetta_protocol_rt::open_state_file(&folder, "project-agents.lock", true);
        let lock = lock.unwrap();
        lock.lock().unwrap();
        vendetta_agents::agents::bindings::save(&folder, "project-agents.json", &declared).unwrap();
        lock
    });

    a1.set("idle", json!([]));
    a2.set("idle", json!([]));

    let a_id = desk.a.0.run(vendetta_base::enrollment::worker_id).unwrap();
    let stands_of = |conv: &str| -> HomeStands {
        let chat = vendetta_protocol::worker_key(&a_id, conv);
        let raw = ask(&desk.a, "home_stands", json!({"chat": chat})).unwrap();
        serde_json::from_value(raw).unwrap()
    };
    wait(
        || {
            format!(
                "both declared chats report trouble: s1={:?}, s2={:?}",
                stands_of(&key1),
                stands_of(&key2),
            )
        },
        || {
            let s1 = stands_of(&key1);
            let s2 = stands_of(&key2);
            (s1.trouble
                .as_deref()
                .is_some_and(|t| t.contains("declared:"))
                && s2
                    .trouble
                    .as_deref()
                    .is_some_and(|t| t.contains("declared:")))
            .then_some(())
        },
    );
    wait(
        || format!("the owner is told of both: {:?}", stuck(&desk.a)),
        || (stuck(&desk.a).len() == 2).then_some(()),
    );
    // Wait until `a`'s scan has already seen both agents idle, then confirm neither `Done::drop`
    // nor `wake()` keeps advancing `homes::seen()` in a loop.
    wait(
        || "a lists both declared agents idle".into(),
        || {
            let agents = desk.a.call("list_agents", json!({}))["agents"].clone();
            let list = agents.as_array()?;
            let idle = |k: &str| {
                list.iter()
                    .any(|e| e["conversation_key"] == k && e["state"] == "idle")
            };
            (idle(&key1) && idle(&key2)).then_some(())
        },
    );
    let before = desk.a.0.run(homes::seen);
    let after = desk
        .a
        .0
        .run(|| homes::rest(before, std::time::Duration::from_millis(250)));
    assert!(
        after <= before + 1,
        "permanently refused chats must not wake each other in a loop (before={before}, after={after})"
    );
}
