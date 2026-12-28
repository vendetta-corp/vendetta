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
    let mut a = Worker::with_tmux("a", forge, |_| String::new());
    let b = Worker::with_tmux("b", forge, |_| toml);
    b.0.launcher(false);
    let large = carried(&a).join("work-at-a").join(SESSION);
    std::fs::create_dir_all(&large).unwrap();
    std::fs::write(large.join("large.txt"), "a large output").unwrap();
    let checkout = a.0.dir.join("shop");
    if let Some((forge, url)) = project {
        forge.clone(url, &checkout);
    }
    let at = project.map_or("", |_| checkout.to_str().unwrap());
    past_in(&mut a, at, &[SESSION], true);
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
        Some(std::fs::read_to_string(found.path).unwrap())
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
        assert_eq!(self.firsts().len(), 1);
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
    desk.move_to("b");
    desk.settled_at_b();
    let folder = PathBuf::from(b_folder(&desk.b));
    assert_ne!(folder, desk.a.0.dir.join("shop"));
    assert!(folder.join("a.txt").is_file(), "{folder:?}");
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
