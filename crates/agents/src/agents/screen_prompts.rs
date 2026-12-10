//! What a harness tells of only on its screen (`screen_prompts`, agy): a
//! running agent quiet for a second has its tmux pane read, at most once a
//! second. A picker of numbered options, its permission prompt, makes it
//! input, "Permission needed", so the apps put its dialog to the owner
//! (`read_agent_dialog`); its prompt waiting with nothing running, as after
//! an interrupt it has no event for, makes it idle, as its harness says why
//! (`screen_idle`). Reading types nothing.

use crate::agents::discovery::Agent;
use crate::terminals::terminal::{Pane, Terminal};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_harness::native::Blocker;
use vendetta_protocol::State;

/// How long a running agent's status stays unchanged before its pane is read.
const QUIET_MS: i64 = 1000;
/// How often one agent's pane is read.
const EVERY: Duration = Duration::from_secs(1);
/// How long a reading is kept for an agent no longer asked about.
const KEPT: Duration = Duration::from_secs(60);

pub(crate) const DETAIL: &str = "Permission needed";

/// What an agent's pane showed.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Prompt,
    Idle(String),
    Neither,
}

/// The last reading of each agent's pane, by its PID, pane, and the time of
/// its status, so a new status reads it again: when, and
/// what it showed.
type Readings = HashMap<(u32, String, i64), (Instant, Shown)>;
vendetta_instance::instance_local! {
    static READ: Mutex<Option<Readings>> = Mutex::new(None);
}

/// Reads each agent in `pane` as input while the pane shows a prompt its
/// harness tells of nowhere else.
pub fn apply(pane: &mut Pane, host: &dyn Terminal) {
    let now = chrono::Utc::now().timestamp_millis();
    for index in 0..pane.agents.len() {
        let agent = &pane.agents[index];
        if !candidate(agent, now)
            || !crate::agents::harness::capabilities(agent.provider.as_str()).screen_prompts
        {
            continue;
        }
        match shown(pane, agent, host) {
            Shown::Prompt => prompted(&mut pane.agents[index]),
            Shown::Idle(detail) => idled(&mut pane.agents[index], detail),
            Shown::Neither => {}
        }
    }
}

/// What `agent`'s pane shows, read at most once a second.
fn shown(pane: &Pane, agent: &Agent, host: &dyn Terminal) -> Shown {
    let key = (agent.pid, pane.id.clone(), agent.updated_ms);
    let cached = {
        let mut read = READ.lock().unwrap_or_else(|poison| poison.into_inner());
        let read = read.get_or_insert_with(HashMap::new);
        read.retain(|_, (at, _)| at.elapsed() < KEPT);
        read.get(&key)
            .filter(|(at, _)| at.elapsed() < EVERY)
            .map(|(_, shown)| shown.clone())
    };
    cached.unwrap_or_else(|| {
        let shown = read(pane, agent, host);
        READ.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(key, (Instant::now(), shown.clone()));
        shown
    })
}

fn read(pane: &Pane, agent: &Agent, host: &dyn Terminal) -> Shown {
    if !crate::agents::dialogs::in_tmux(Some(pane)) {
        return Shown::Neither;
    }
    let Ok(screen) = host.capture(pane, 0) else {
        return Shown::Neither;
    };
    let provider = agent.provider.as_str();
    if let Some(Blocker::Choice { .. }) = crate::agents::dialogs::blocker(provider, &screen) {
        return Shown::Prompt;
    }
    crate::agents::harness_link::link(provider)
        .ok()
        .and_then(|link| link.get().screen_idle(&screen).ok().flatten())
        .map_or(Shown::Neither, Shown::Idle)
}

/// A running agent whose status has not changed for a second.
fn candidate(agent: &Agent, now_ms: i64) -> bool {
    agent.state == State::Running && now_ms - agent.updated_ms >= QUIET_MS
}

fn idled(agent: &mut Agent, detail: String) {
    agent.state = State::Idle;
    agent.question_pending = false;
    agent.detail = detail;
}

fn prompted(agent: &mut Agent) {
    agent.state = State::Input;
    agent.question_pending = false;
    agent.detail = DETAIL.into();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_quiet_running_agent_is_read_and_a_prompt_reads_as_input() {
        let mut agent: Agent = serde_json::from_value(serde_json::json!({
            "provider": "agy", "title": "", "pid": 1, "session_id": "", "state": "running",
            "question_pending": false, "detail": "Tool: run_command", "updated_ms": 10_000,
            "source": "hook", "cwd": "/w",
        }))
        .unwrap();
        assert!(!candidate(&agent, 10_500));
        assert!(candidate(&agent, 11_000));
        prompted(&mut agent);
        assert_eq!((agent.state, agent.detail.as_str()), (State::Input, DETAIL));
        assert!(!agent.question_pending);
        assert!(!candidate(&agent, 20_000));
        idled(&mut agent, "Interrupted".into());
        assert_eq!(
            (agent.state, agent.detail.as_str()),
            (State::Idle, "Interrupted")
        );
    }
}
