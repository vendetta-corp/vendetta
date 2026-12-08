//! Permission prompts a harness tells of only on its screen (`screen_prompts`,
//! agy): a running agent quiet for a second has its tmux pane read, at most
//! once a second, for a picker of numbered options; while one shows, the
//! agent reads as input, "Permission needed", so the apps put its dialog to
//! the owner (`read_agent_dialog`). Reading types nothing.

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

/// The last reading of each agent's pane, by its PID and pane: when, and
/// whether a prompt showed.
type Readings = HashMap<(u32, String), (Instant, bool)>;
static READ: Mutex<Option<Readings>> = Mutex::new(None);

/// Reads each agent in `pane` as input while the pane shows a prompt its
/// harness tells of nowhere else.
pub(crate) fn apply(pane: &mut Pane, host: &dyn Terminal) {
    let now = chrono::Utc::now().timestamp_millis();
    for index in 0..pane.agents.len() {
        let agent = &pane.agents[index];
        if candidate(agent, now)
            && crate::agents::harness::capabilities(agent.provider.as_str()).screen_prompts
            && shown(pane, agent, host)
        {
            prompted(&mut pane.agents[index]);
        }
    }
}

/// Whether `agent`'s pane shows a prompt, read at most once a second.
fn shown(pane: &Pane, agent: &Agent, host: &dyn Terminal) -> bool {
    let key = (agent.pid, pane.id.clone());
    let cached = {
        let mut read = READ.lock().unwrap_or_else(|poison| poison.into_inner());
        let read = read.get_or_insert_with(HashMap::new);
        read.retain(|_, (at, _)| at.elapsed() < KEPT);
        read.get(&key)
            .filter(|(at, _)| at.elapsed() < EVERY)
            .map(|(_, shown)| *shown)
    };
    cached.unwrap_or_else(|| {
        let shown = matches!(
            crate::agents::dialogs::pane_blocker(agent, Some(pane), host),
            Some(Blocker::Choice { .. })
        );
        READ.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(key, (Instant::now(), shown));
        shown
    })
}

/// A running agent whose status has not changed for a second.
fn candidate(agent: &Agent, now_ms: i64) -> bool {
    agent.state == State::Running && now_ms - agent.updated_ms >= QUIET_MS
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
    }
}
