//! What a harness tells of only on its screen (`screen_prompts`, agy): a
//! running agent quiet for a second has its pane read, at most once a
//! second. A picker of numbered options, its permission prompt, makes it
//! input, "Permission needed", so the apps put its dialog to the owner
//! (`read_agent_dialog`); its prompt waiting with nothing running, as after
//! an interrupt it has no event for, makes it idle, as its harness says why,
//! and what still runs (its background tasks) names its detail
//! (`screen_status`), or says that it compacts. An idle one quiet for a second
//! is read every 10 s: a background task its screen shows makes it running. An agent whose Mod says
//! its command may open a dialog the Mod cannot see (`unseen`: Claude's model
//! switch) is read once a second while that command runs, and is input while
//! the dialog shows. One whose harness tells what has its terminal's keys
//! (`terminal_holds`, Codex) is read once a second while its pane's title asks
//! for the owner, as not every question or approval has an event: it asks what
//! the screen does, and is read every 5 s once its prompt keeps the keys, as
//! under a question that can wait. One that never reported is read every 10 s,
//! as it may ask whether to trust its folder first, and once a second while it
//! asks, its harness's sign-in or first setup told apart from a question, as
//! only the owner completes those. One in a pane the owner named, whose listed title is that name, has
//! its own read with its screen: every 5 s in a turn, else every 10 s, and once
//! a second while it asks. A pane that cannot be read keeps what it last
//! showed, and is read again after 10 s. Reading types nothing.

use crate::agents::discovery::Agent;
use crate::terminals::terminal::{Pane, Terminal};
use anyhow::Result;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_harness::native::{self, Blocker, Dialog, Holds};
use vendetta_protocol::State;

/// How long a running agent's status stays unchanged before its pane is read.
const QUIET_MS: i64 = 1000;
/// How often one running agent's pane is read.
const EVERY: Duration = Duration::from_secs(1);
/// How often an idle one's is, as a turn agy ends fully idle can leave a
/// background task running, which only its screen shows; and one that could
/// not be read, as each try may wait out its terminal.
const EVERY_IDLE: Duration = Duration::from_secs(10);
/// How often one whose title asks is read once its prompt has kept the keys for
/// [`SETTLED`] readings, and one in a turn whose title is not listed.
const EVERY_LATER: Duration = Duration::from_secs(5);
const SETTLED: u32 = 3;
/// How long a reading is kept for an agent no longer asked about.
const KEPT: Duration = Duration::from_secs(60);

pub(crate) const DETAIL: &str = "Permission needed";

/// What an agent's pane showed.
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    Prompt,
    Question,
    /// Its harness's sign-in or first setup, by the detail that says so.
    Setup(&'static str),
    Approval,
    Idle(String),
    Running(String),
    Compacting,
    Neither,
}

/// A reading of a pane: when, what it showed, or showed last when it could
/// not be read, and whether it could.
struct Reading {
    at: Instant,
    shown: Shown,
    read: bool,
    /// How many readings in a row showed just that.
    times: u32,
}

/// How often a pane is read, by what it shows.
#[derive(Clone, Copy)]
enum Pace {
    Every(Duration),
    /// Its title says that it asks.
    Titled,
    /// Nothing listed says whether it asks: this often until it does.
    Untold(Duration),
}

impl Pace {
    fn after(self, last: &Reading) -> Duration {
        match self {
            _ if !last.read => EVERY_IDLE,
            Self::Every(every) => every,
            Self::Titled if last.shown == Shown::Neither && last.times >= SETTLED => EVERY_LATER,
            Self::Titled => EVERY,
            Self::Untold(every) if last.shown == Shown::Neither => every,
            Self::Untold(_) => EVERY,
        }
    }
}

/// The last reading of each agent's pane, by its PID, pane, and the time of
/// its status, so a new status reads it again; one for a dialog its Mod names
/// by that dialog alone, which outlasts a status.
type Readings = HashMap<(u32, String, i64), Reading>;
vendetta_instance::instance_local! {
    static READ: Mutex<Option<Readings>> = Mutex::new(None);
}

/// Reads each agent in `pane` as input while the pane shows a prompt its
/// harness tells of nowhere else; `unseen` by pid, as its record names it.
pub fn apply(pane: &mut Pane, host: &dyn Terminal, unseen: &HashMap<u32, Dialog>) {
    let now = chrono::Utc::now().timestamp_millis();
    for index in 0..pane.agents.len() {
        let agent = &pane.agents[index];
        if let Some(unseen) = unseen.get(&agent.pid) {
            // One with its own question or approval open is told that alone.
            if matches!(agent.state, State::Idle | State::Running | State::Limited)
                && shown(&pane.id, agent, &unseen.id, Pace::Every(EVERY), || {
                    let asks = crate::agents::dialogs::on_pane(unseen, agent, Some(pane), host)?;
                    Ok(if asks { Shown::Prompt } else { Shown::Neither })
                }) == Shown::Prompt
            {
                let detail = native::detail(agent.provider.as_str(), "input");
                prompted(&mut pane.agents[index], detail);
            }
            continue;
        }
        let its = crate::agents::harness::of(agent);
        if its.terminal_holds {
            if let Some(pace) = may_ask(agent, pane, now) {
                let read = || asked(pane, agent, host);
                match shown(&pane.id, agent, "", pace, read) {
                    Shown::Question => {
                        asks(
                            &mut pane.agents[index],
                            State::Input,
                            "Question needs an answer",
                        );
                    }
                    Shown::Setup(detail) => asks(&mut pane.agents[index], State::Input, detail),
                    Shown::Approval => asks(&mut pane.agents[index], State::Approval, DETAIL),
                    _ => {}
                }
            }
            continue;
        }
        if !its.screen_prompts {
            continue;
        }
        if candidate(agent, now) {
            match shown(&pane.id, agent, "", Pace::Every(EVERY), || {
                read(pane, agent, host)
            }) {
                Shown::Prompt => prompted(&mut pane.agents[index], DETAIL.into()),
                Shown::Idle(detail) => idled(&mut pane.agents[index], detail),
                Shown::Running(detail) => pane.agents[index].detail = detail,
                Shown::Compacting => compacts(&mut pane.agents[index]),
                Shown::Question | Shown::Setup(_) | Shown::Approval | Shown::Neither => {}
            }
        } else if waiting(agent, now)
            && let Shown::Running(detail) =
                shown(&pane.id, agent, "", Pace::Every(EVERY_IDLE), || {
                    read(pane, agent, host)
                })
        {
            working(&mut pane.agents[index], detail);
        }
    }
}

/// What `agent`'s pane shows, read at most as often as `pace` says, for the dialog
/// `unseen` names apart: one command's is never taken for the next one's.
fn shown(
    pane: &str,
    agent: &Agent,
    unseen: &str,
    pace: Pace,
    read: impl FnOnce() -> Result<Shown>,
) -> Shown {
    let status = if unseen.is_empty() {
        agent.updated_ms
    } else {
        0
    };
    let key = (agent.pid, format!("{pane} {unseen}"), status);
    let last = {
        let mut known = READ.lock().unwrap_or_else(|poison| poison.into_inner());
        let known = known.get_or_insert_with(HashMap::new);
        known.retain(|_, reading| reading.at.elapsed() < KEPT);
        match known.get(&key) {
            Some(last) if last.at.elapsed() < pace.after(last) => return last.shown.clone(),
            last => last.map(|last| (last.shown.clone(), last.times)),
        }
    };
    let now = read();
    let read = now.is_ok();
    let (before, times) = last.unwrap_or((Shown::Neither, 0));
    let shown = now.unwrap_or_else(|_| before.clone());
    let times = if shown == before { times + 1 } else { 1 };
    READ.lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(
            key,
            Reading {
                at: Instant::now(),
                shown: shown.clone(),
                read,
                times,
            },
        );
    shown
}

/// Every reading grown too old to stand for another.
#[cfg(test)]
pub(crate) fn expire() {
    let mut known = READ.lock().unwrap();
    for reading in known.iter_mut().flat_map(|known| known.values_mut()) {
        reading.at -= EVERY_IDLE;
    }
}

/// How often `agent`, whose harness tells what has its terminal's keys, is
/// read for a question or an approval it reported nowhere: none while nothing
/// says that it may ask one.
fn may_ask(agent: &Agent, pane: &Pane, now_ms: i64) -> Option<Pace> {
    let told = agent.question_pending
        || !matches!(
            agent.state,
            State::Idle | State::Input | State::Running | State::Limited
        );
    if told {
        return None;
    }
    if !pane.title_fixed && titled_asking(agent, &pane.title)? {
        return Some(Pace::Titled);
    }
    if agent.session_id.is_empty() && agent.state == State::Idle {
        return Some(Pace::Untold(EVERY_IDLE));
    }
    let every = if agent.state == State::Running {
        EVERY_LATER
    } else {
        EVERY_IDLE
    };
    (pane.title_fixed && now_ms - agent.updated_ms >= QUIET_MS).then_some(Pace::Untold(every))
}

/// Whether `title`, of `agent`'s pane, says that it asks its owner; none for a
/// harness that is gone.
fn titled_asking(agent: &Agent, title: &str) -> Option<bool> {
    let harness = vendetta_base::harnesses::get(agent.provider.as_str())?;
    let asks = &harness.declaration.pane_title;
    Some(asks.asks(crate::agents::titles::terminal(title)))
}

/// Whether the title of `pane`, read with its screen, says that `agent` asks
/// its owner, as no menu a command opened does; none when that is not known.
pub fn asks_now(agent: &Agent, pane: &Pane, host: &dyn Terminal) -> Option<bool> {
    titled_asking(agent, &host.screen(pane).ok()?.title?)
}

fn asked(pane: &Pane, agent: &Agent, host: &dyn Terminal) -> Result<Shown> {
    // Its first question, on its folder, comes before it sets any title.
    let own = pane.title_fixed && !agent.session_id.is_empty();
    if pane.dead || own && asks_now(agent, pane, host) == Some(false) {
        return Ok(Shown::Neither);
    }
    Ok(
        match crate::agents::screen_input::holds(agent, Some(pane), host, "")? {
            Some(Holds::Approval) => Shown::Approval,
            Some(Holds::View(view)) => match first_run(&view) {
                Some(detail) if agent.session_id.is_empty() => Shown::Setup(detail),
                _ => Shown::Question,
            },
            _ => Shown::Neither,
        },
    )
}

/// Whether `view`, on the terminal of an agent that never reported, is its
/// harness's sign-in or first setup, by the detail that says so.
fn first_run(view: &Blocker) -> Option<&'static str> {
    let (text, options) = match view {
        Blocker::Choice {
            question, options, ..
        } => (question.as_deref(), options.as_slice()),
        Blocker::Field { question, .. } => (question.as_deref(), [].as_slice()),
        Blocker::Unknown { text } | Blocker::Pager { text, .. } => {
            (Some(text.as_str()), [].as_slice())
        }
        Blocker::Panel { .. } => return None,
    };
    let said: Vec<String> = text
        .into_iter()
        .chain(options.iter().map(|option| option.label.as_str()))
        .map(str::to_lowercase)
        .collect();
    let says = |words: &str| said.iter().any(|said| said.contains(words));
    if says("sign in") || says("log in") {
        Some(vendetta_protocol::history::SIGN_IN)
    } else {
        says("welcome to").then_some(vendetta_protocol::history::SETUP)
    }
}

/// It waits for the owner in its terminal, by its harness's words for it.
fn asks(agent: &mut Agent, state: State, detail: &str) {
    agent.state = state;
    agent.question_pending = state == State::Input;
    agent.detail = detail.into();
}

fn read(pane: &Pane, agent: &Agent, host: &dyn Terminal) -> Result<Shown> {
    if pane.dead {
        return Ok(Shown::Neither);
    }
    let screen = host.capture(pane, 0)?;
    let provider = agent.provider.as_str();
    if let Some(Blocker::Choice { .. }) = crate::agents::dialogs::blocker(provider, &screen)? {
        return Ok(Shown::Prompt);
    }
    let status = crate::agents::harness_link::link(provider)?
        .get()
        .screen_status(&screen)?;
    Ok(match status {
        Some(status) if status.compacting => Shown::Compacting,
        Some(status) if status.idle => Shown::Idle(status.detail),
        Some(status) => Shown::Running(status.detail),
        None => Shown::Neither,
    })
}

/// A running agent whose status has not changed for a second.
fn candidate(agent: &Agent, now_ms: i64) -> bool {
    agent.state == State::Running && now_ms - agent.updated_ms >= QUIET_MS
}

/// An idle agent, or one waiting for the owner, whose status has not changed
/// for a second.
fn waiting(agent: &Agent, now_ms: i64) -> bool {
    matches!(agent.state, State::Idle | State::Input)
        && !agent.question_pending
        && now_ms - agent.updated_ms >= QUIET_MS
}

/// Its screen shows work its status does not: background tasks.
fn working(agent: &mut Agent, detail: String) {
    agent.state = State::Running;
    agent.detail = detail;
}

/// It compacts since its status last changed, as far as its screen tells.
fn compacts(agent: &mut Agent) {
    agent.compacting_ms.get_or_insert(agent.updated_ms);
}

fn idled(agent: &mut Agent, detail: String) {
    agent.state = State::Idle;
    agent.question_pending = false;
    agent.detail = detail;
}

fn prompted(agent: &mut Agent, detail: String) {
    agent.state = State::Input;
    agent.question_pending = false;
    agent.detail = detail;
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
        prompted(&mut agent, DETAIL.into());
        assert_eq!((agent.state, agent.detail.as_str()), (State::Input, DETAIL));
        assert!(!agent.question_pending);
        assert!(!candidate(&agent, 20_000));
        assert!(waiting(&agent, 20_000));
        working(&mut agent, "Background task: sleep 9".into());
        assert_eq!(agent.state, State::Running);
        assert!(!waiting(&agent, 20_000));
        assert_eq!(
            [
                ("first", Shown::Prompt),
                ("next", Shown::Neither),
                ("first", Shown::Neither)
            ]
            .map(|(unseen, now)| shown(
                "%1",
                &agent,
                unseen,
                Pace::Every(EVERY_IDLE),
                || Ok(now)
            )),
            [Shown::Prompt, Shown::Neither, Shown::Prompt],
            "one command's dialog was taken for the next one's"
        );
        for (text, detail) in [
            (
                "Welcome to Codex\nSign in\nPress enter to continue",
                Some(vendetta_protocol::history::SIGN_IN),
            ),
            (
                "Welcome to Codex\nDo you trust the contents of this directory?",
                Some(vendetta_protocol::history::SETUP),
            ),
            ("Select Model and Effort", None),
        ] {
            assert_eq!(first_run(&Blocker::Unknown { text: text.into() }), detail);
        }
        let reading = |shown, times| Reading {
            at: Instant::now(),
            shown,
            read: true,
            times,
        };
        for (pace, shown, times, every) in [
            (Pace::Titled, Shown::Question, 9, EVERY),
            (Pace::Titled, Shown::Neither, 1, EVERY),
            (Pace::Titled, Shown::Neither, SETTLED, EVERY_LATER),
            (Pace::Untold(EVERY_IDLE), Shown::Question, 1, EVERY),
            (Pace::Untold(EVERY_IDLE), Shown::Neither, 1, EVERY_IDLE),
        ] {
            assert_eq!(pace.after(&reading(shown, times)), every);
        }
        compacts(&mut agent);
        assert_eq!(agent.compacting_ms, Some(agent.updated_ms));
        assert_eq!(agent.state, State::Running);
        idled(&mut agent, "Interrupted".into());
        assert_eq!(
            (agent.state, agent.detail.as_str()),
            (State::Idle, "Interrupted")
        );
    }
}
