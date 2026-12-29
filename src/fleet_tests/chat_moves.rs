//! A chat that goes on at another computer, broken off after each step of the way: it is whole, and
//! goes on, on exactly one of the two, whether the move goes on then or is given up.

use super::reopen_elsewhere::live;
use super::*;
use crate::worker::moves::BREAKS;
use vendetta_agents::agents::{harness, history, homes, message_log::inbox};
use vendetta_layers_testing::CARRIED;
use vendetta_protocol::rpc::homes::{HomeStands, HomeState};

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
        let found = found.unwrap()?;
        // It may go just then.
        std::fs::read_to_string(found.path).ok()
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

/// Given up and begun again while b was off, which had saved a first message by then: its agent is
/// told once where it is.
#[test]
fn a_first_message_of_a_move_given_up_is_taken_back_by_the_next() {
    let mut desk = desk();
    broken(&desk, "said");
    let next = desk.b.0.leave(&[]).unwrap();
    desk.move_to("a");
    desk.move_to("b");
    desk.b.0.come_back(next).unwrap();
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

    // One started a moment ago is in no list yet.
    desk.a.owner("list_agents", json!({}));
    let folder = desk.a.0.dir.join("fresh");
    std::fs::create_dir_all(&folder).unwrap();
    let _fresh = desk.a.0.start_agent(&folder, "fresh");
    let fresh = vendetta_protocol::conversation_key("", "fixture", 0, "", "fresh");
    let fresh = vendetta_protocol::worker_key(a_id, &fresh).unwrap();
    refused(moves(&fresh, &desk.b_id, 1, false), "chat_runs: ");

    // One that no list can show runs all the same.
    let mut process = std::process::Command::new("sleep")
        .arg("600")
        .spawn()
        .unwrap();
    (desk.a.0).run(|| {
        let mut entry = history::recorded(&key()).remove(0);
        entry.pid = process.id();
        entry.boot = vendetta_ui_common::process::boot_id().into();
        entry.process_start = vendetta_protocol_rt::process::process_start(entry.pid);
        history::save_before_idle_stop(&entry).unwrap();
        assert_eq!(history::running(&key()).len(), 1);
    });
    refused(moves(&desk.chat, &desk.b_id, 1, false), "chat_runs: ");
    process.kill().unwrap();
    process.wait().unwrap();

    let keep = |kept: bool| {
        desk.a
            .owner("keep_agents", json!({"agents": [key()], "kept": kept}))
    };
    keep(true);
    refused(moves(&desk.chat, &desk.b_id, 1, true), "owner_only: ");
    desk.b.0.run(|| BREAKS.lock().unwrap().0 = Some("fetched"));
    moves(&desk.chat, &desk.b_id, 1, false).unwrap();
    // Nor does a manager end what the owner began.
    refused(moves(&desk.chat, a_id, 2, true), "owner_only: ");
    keep(false);
    let given_up = moves(&desk.chat, a_id, 2, true).unwrap();
    assert_eq!(given_up["state"], "settled", "{given_up}");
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

/// Says `request` to the chat at `worker`, with a file of that computer's: its path.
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
    file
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
    assert!(!std::path::Path::new(&file).exists());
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
        format!("[harnesses.carried]\ncommand = [{:?}]\n", desk.starts)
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
