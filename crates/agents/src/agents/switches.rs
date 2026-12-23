//! Model switches still under way when their caller was answered: Claude's
//! hooks take their time, it asks the person first, or one waits behind
//! another or a running turn. Until the newest is over, the launch a restore
//! repeats takes whichever took, whatever was refused after it.
//! Kept in memory: a worker that restarts meanwhile saves none.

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
}

vendetta_instance::instance_local! {
    static FOLLOWED: Mutex<Vec<(Instant, Switch)>> = Mutex::new(Vec::new());
}

fn followed() -> std::sync::MutexGuard<'static, Vec<(Instant, Switch)>> {
    FOLLOWED.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub fn follow(switch: Switch) {
    forget(switch.agent.pid);
    followed().push((Instant::now(), switch));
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
        let newest = (!gone)
            .then(|| interactive::inspect(&switch.agent, &switch.start).ok()?)
            .flatten()
            .and_then(|inspection| inspection.switch);
        let (took, over) = look(newest, &switch.command);
        if !(gone || over || took.is_some()) {
            continue;
        }
        // Held while saving, so a choice made meanwhile is saved after it.
        let mut held = followed();
        let Some(index) = held
            .iter()
            .position(|(_, other)| other.command == switch.command)
        else {
            continue;
        };
        if took.is_some() && held[index].1.saved != took {
            held[index].1.saved = took.clone();
            if let Err(error) = launch::rechoose(
                &switch.server,
                switch.pane_pid,
                &switch.pane_start,
                &switch.agent.provider,
                &switch.agent.session_id,
                &Choice {
                    model: took,
                    effort: None,
                },
            ) {
                eprintln!("Saved launch not updated: {error:#}");
            }
        }
        if gone || over {
            held.remove(index);
        }
    }
}

/// What the bridge's newest switch says took, even while that one runs or
/// asks, and whether `command` is over.
fn look(newest: Option<ModelSwitch>, command: &str) -> (Option<String>, bool) {
    match newest {
        Some(switch) => (switch.took, !switch.running && switch.id == command),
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
            )
        };
        let opus = || Some("opus".to_owned());
        assert_eq!(super::look(None, "haiku's"), (None, false));
        assert_eq!(look("opus's", true, None), (None, false));
        // It took, and the one sent meanwhile is still held.
        assert_eq!(look("opus's", false, Some("opus")), (opus(), false));
        // That one runs, or waits for an answer: a restore meanwhile needs it.
        assert_eq!(look("haiku's", true, Some("opus")), (opus(), false));
        // Refused, that one leaves it.
        assert_eq!(look("haiku's", false, Some("opus")), (opus(), true));
        assert_eq!(look("haiku's", false, None), (None, true));
    }
}
