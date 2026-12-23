//! Model switches still under way when their caller was answered: Claude's
//! hooks take their time, it asks the person first, or one waits behind
//! another. Until the newest is over, the launch a restore repeats takes
//! whichever took, whatever was refused after it.
//! One queued behind a running turn is saved at once, as that turn may outlast
//! this worker or the agent: refused, what the launch had before is put back.
//! Kept in memory: a worker that restarts meanwhile saves none, and leaves a
//! queued one saved, refused or not.

use crate::agents::{discovery::Agent, harnesses::Choice, interactive, launch};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use vendetta_harness::native::ModelSwitch;

/// How long one is followed: its question may wait for the person.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// A switch to follow, one per agent process: the newest.
#[derive(Clone)]
pub struct Switch {
    pub agent: Agent,
    /// The agent's process start.
    pub start: String,
    /// The bridge's command id.
    pub command: String,
    /// What it last saved for it.
    pub saved: Option<String>,
    pub server: String,
    pub pane_pid: u32,
    pub pane_start: String,
    /// The saved launch has its model already.
    pub ahead: Option<Ahead>,
}

/// A model the saved launch took before the agent did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ahead {
    pub model: String,
    /// The launch's own arguments for its model before it.
    pub earlier: Vec<String>,
}

/// What a switch has the saved launch take.
#[derive(Debug, PartialEq, Eq)]
enum Save {
    Model(String),
    /// What it had before: the agent never left it.
    Earlier(Ahead),
}

vendetta_instance::instance_local! {
    static FOLLOWED: Mutex<Vec<(Instant, Switch)>> = Mutex::new(Vec::new());
}

fn followed() -> std::sync::MutexGuard<'static, Vec<(Instant, Switch)>> {
    FOLLOWED.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Follows `switch` in place of the agent's last one. What that one saved
/// ahead stays to be put back, unless this one says what is.
pub fn follow(mut switch: Switch) {
    let mut held = followed();
    if let Some(index) = held
        .iter()
        .position(|(_, other)| other.agent.pid == switch.agent.pid)
    {
        let (_, last) = held.remove(index);
        switch.ahead = switch.ahead.or(last.ahead);
    }
    held.push((Instant::now(), switch));
}

/// What the agent's saved launch had for its model before a switch still
/// followed was saved ahead.
pub fn earlier(pid: u32) -> Option<Vec<String>> {
    let held = followed();
    let (_, switch) = held.iter().find(|(_, switch)| switch.agent.pid == pid)?;
    switch.ahead.as_ref().map(|ahead| ahead.earlier.clone())
}

/// Drops the agent's followed switch: a later choice is its model.
pub fn forget(pid: u32) {
    followed().retain(|(_, switch)| switch.agent.pid != pid);
}

/// Looks once at each followed switch, and saves what took.
pub fn refresh() {
    let now = followed().clone();
    for (at, switch) in now {
        let gone = crate::agents::discovery::process_start(switch.agent.pid) != switch.start
            || at.elapsed() > KEPT;
        let inspection = (!gone)
            .then(|| interactive::inspect(&switch.agent, &switch.start).ok()?)
            .flatten();
        let ended = inspection
            .as_ref()
            .is_some_and(|inspection| inspection.settled.contains(&switch.command));
        let newest = inspection.and_then(|inspection| inspection.switch);
        settle(&switch, newest, ended, gone);
    }
}

/// Saves what `newest`, its bridge's, says of `switch`, and follows it no
/// longer once it is over or its process `gone`; `ended`, the bridge told that
/// its run is.
fn settle(switch: &Switch, newest: Option<ModelSwitch>, ended: bool, gone: bool) {
    let (took, over) = look(newest, &switch.command, ended);
    // Held while saving, so a choice made meanwhile is saved after it.
    let mut held = followed();
    let Some(index) = held
        .iter()
        .position(|(_, other)| other.command == switch.command)
    else {
        return;
    };
    let switch = &mut held[index].1;
    let saved = match to_save(switch.ahead.as_ref(), took, over) {
        Some(Save::Model(model)) if switch.saved.as_ref() == Some(&model) => Ok(()),
        Some(Save::Model(model)) => {
            switch.saved = Some(model.clone());
            launch::rechoose(
                &switch.server,
                switch.pane_pid,
                &switch.pane_start,
                &switch.agent.provider,
                &switch.agent.session_id,
                &Choice {
                    model: Some(model),
                    effort: None,
                },
            )
            .map(drop)
        }
        Some(Save::Earlier(ahead)) => launch::restore_model(
            &switch.server,
            switch.pane_pid,
            &switch.pane_start,
            &switch.agent.provider,
            &switch.agent.session_id,
            &ahead.model,
            &ahead.earlier,
        ),
        None => Ok(()),
    };
    if let Err(error) = saved {
        eprintln!("Saved launch not updated: {error:#}");
    }
    if gone || over {
        held.remove(index);
    }
}

/// What the saved launch takes of a switch that is `over` or not, `took` what
/// the agent runs on of those Vendetta sent. Saved `ahead`, it has the model
/// until the switch is over: what took by then may be of an earlier one.
fn to_save(ahead: Option<&Ahead>, took: Option<String>, over: bool) -> Option<Save> {
    match (ahead, took) {
        (None, took) => took.map(Save::Model),
        (Some(_), _) if !over => None,
        (Some(ahead), Some(took)) => (took != ahead.model).then_some(Save::Model(took)),
        (Some(ahead), None) => Some(Save::Earlier(ahead.clone())),
    }
}

/// What the bridge's newest switch says took, even while that one runs or
/// asks, and whether `command` is over: it is the newest one, or it `ended`
/// and another held behind it, which nothing follows, has started since. One
/// just started tells of nothing that took, though something may have.
fn look(newest: Option<ModelSwitch>, command: &str, ended: bool) -> (Option<String>, bool) {
    match newest {
        Some(switch) => {
            let over = if switch.id == command {
                !switch.running
            } else {
                ended && (switch.took.is_some() || !switch.running)
            };
            (switch.took, over)
        }
        None => (None, false),
    }
}

/// Whether the switch to `model` its bridge ran at once is over with the agent
/// on another: a hook of the owner's, or Claude itself, refused it. A bridge
/// that tells of no switch says nothing.
pub fn refused(newest: Option<&ModelSwitch>, model: &str) -> bool {
    newest.is_some_and(|switch| !switch.running && switch.took.as_deref() != Some(model.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_over_with_another_model_was_refused() {
        let refused = |running, took: Option<&str>| {
            let switch = ModelSwitch {
                id: "haiku's".into(),
                running,
                took: took.map(str::to_owned),
            };
            super::refused(Some(&switch), "haiku ")
        };
        assert!(refused(false, Some("opus")));
        assert!(refused(false, None));
        assert!(!refused(false, Some("haiku")));
        assert!(!refused(true, Some("opus")));
        assert!(!super::refused(None, "haiku"));
    }

    #[test]
    fn what_took_is_saved_until_the_newest_switch_is_over() {
        let look = |id: &str, running, took: Option<&str>| {
            look(
                Some(ModelSwitch {
                    id: id.into(),
                    running,
                    took: took.map(str::to_owned),
                }),
                "haiku's",
                false,
            )
        };
        let opus = || Some("opus".to_owned());
        assert_eq!(super::look(None, "haiku's", false), (None, false));
        assert_eq!(look("opus's", true, None), (None, false));
        // It took, and the one sent meanwhile is still held.
        assert_eq!(look("opus's", false, Some("opus")), (opus(), false));
        // That one runs, or waits for an answer: a restore meanwhile needs it.
        assert_eq!(look("haiku's", true, Some("opus")), (opus(), false));
        // Refused, that one leaves it.
        assert_eq!(look("haiku's", false, Some("opus")), (opus(), true));
        assert_eq!(look("haiku's", false, None), (None, true));
    }

    /// An agent whose saved launch runs `command`, on a state folder of its
    /// own.
    fn launched(command: &[&str], test: impl FnOnce()) {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("switches");
        instance.set_var("XDG_STATE_HOME", dir.path());
        instance.run(|| {
            launch::save_for_test("server", PID, "7", "fixture", command);
            test();
        });
    }

    const PID: u32 = 4_000_001;

    /// The model arguments of its saved launch.
    fn saved() -> Vec<String> {
        launch::model_arguments("server", PID, "7", "fixture", "session", "any")
            .unwrap()
            .unwrap()
    }

    /// Queues a switch to `model` behind its turn, as `set_agent_choice` does.
    fn queue(command: &str, model: &str) -> Switch {
        let earlier = earlier(PID).unwrap_or_else(saved);
        let choice = Choice {
            model: Some(model.into()),
            effort: None,
        };
        forget(PID);
        assert!(launch::rechoose("server", PID, "7", "fixture", "session", &choice).unwrap());
        let agent = Agent {
            provider: "fixture".parse().unwrap(),
            title: String::new(),
            pid: PID,
            session_id: "session".into(),
            state: vendetta_protocol::State::Running,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: String::new(),
            cwd: String::new(),
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            background: None,
            turn_started_ms: None,
            permission_mode: None,
        };
        let switch = Switch {
            agent,
            start: "7".into(),
            command: command.into(),
            saved: None,
            server: "server".into(),
            pane_pid: PID,
            pane_start: "7".into(),
            ahead: Some(Ahead {
                model: model.into(),
                earlier,
            }),
        };
        follow(switch.clone());
        switch
    }

    fn told(id: &str, running: bool, took: Option<&str>) -> Option<ModelSwitch> {
        Some(ModelSwitch {
            id: id.into(),
            running,
            took: took.map(str::to_owned),
        })
    }

    #[test]
    fn a_queued_switch_stays_saved_while_it_waits_and_when_its_agent_ends_first() {
        launched(&["/bin/fixture", "--model=sonnet"], || {
            let opus = queue("opus's", "opus");
            assert_eq!(saved(), ["--model=opus"]);
            // The newest its bridge ran is still an earlier one.
            settle(
                &opus,
                told("earlier's", false, Some("sonnet")),
                false,
                false,
            );
            settle(&opus, told("opus's", true, Some("sonnet")), false, false);
            assert_eq!(saved(), ["--model=opus"]);
            settle(&opus, None, false, true);
            assert_eq!(saved(), ["--model=opus"]);
            assert!(followed().is_empty());
        });
    }

    #[test]
    fn a_queued_switch_refused_puts_back_the_launch_it_found() {
        for (command, model) in [
            (&["/bin/fixture", "--model=sonnet", "--yolo"][..], "sonnet"),
            (&["/bin/fixture", "--yolo"][..], ""),
        ] {
            launched(command, || {
                let before = saved();
                assert_eq!(before.concat().replace("--model=", ""), model);
                let opus = queue("opus's", "opus");
                assert_eq!(saved(), ["--model=opus"]);
                settle(&opus, told("opus's", false, None), false, false);
                assert_eq!(saved(), before);
                assert!(followed().is_empty());
            });
        }
    }

    #[test]
    fn of_two_queued_switches_the_last_that_took_stays_saved() {
        let two = |after_first: Option<&str>, after_second: Option<&str>| {
            let mut left = Vec::new();
            launched(&["/bin/fixture", "--model=sonnet"], || {
                queue("opus's", "opus");
                let haiku = queue("haiku's", "haiku");
                settle(&haiku, told("opus's", false, after_first), false, false);
                assert_eq!(saved(), ["--model=haiku"]);
                settle(&haiku, told("haiku's", false, after_second), false, false);
                left = saved();
            });
            left
        };
        assert_eq!(two(Some("opus"), Some("haiku")), ["--model=haiku"]);
        assert_eq!(two(Some("opus"), Some("opus")), ["--model=opus"]);
        assert_eq!(two(None, None), ["--model=sonnet"]);
    }

    #[test]
    fn a_slow_switch_after_a_queued_one_can_still_put_back_what_was_before() {
        launched(&["/bin/fixture", "--model=sonnet"], || {
            let opus = queue("opus's", "opus");
            let slow = Switch {
                command: "haiku's".into(),
                ahead: None,
                ..opus
            };
            follow(slow.clone());
            settle(&slow, told("haiku's", false, None), false, false);
            assert_eq!(saved(), ["--model=sonnet"]);
        });
    }

    #[test]
    fn a_queued_switch_ends_though_another_command_started_right_behind_it() {
        for (took, left) in [
            (Some("sonnet"), "--model=sonnet"),
            (Some("opus"), "--model=opus"),
        ] {
            launched(&["/bin/fixture", "--model=sonnet"], || {
                let opus = queue("opus's", "opus");
                // The typed one is held behind it, then runs: what took is told
                // a moment later.
                settle(&opus, told("earlier's", false, None), false, false);
                settle(&opus, told("typed", true, None), true, false);
                assert_eq!(saved(), ["--model=opus"]);
                assert_eq!(followed().len(), 1);
                settle(&opus, told("typed", true, took), true, false);
                assert_eq!(saved(), [left]);
                assert!(followed().is_empty());
            });
        }
        // Both refused, with nothing that took before.
        launched(&["/bin/fixture"], || {
            let opus = queue("opus's", "opus");
            settle(&opus, told("typed", false, None), true, false);
            assert_eq!(saved(), [""; 0]);
        });
    }
}
