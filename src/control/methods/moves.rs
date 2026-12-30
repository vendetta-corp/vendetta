//! `move_agent`: a chat goes on at another of the owner's computers, or says how that stands. Who
//! may delete a chat may move it, and it is asked here, before the coordinator hears of it: from
//! there on nobody can tell who asked.

use super::*;
use crate::control::methods::auth::CalledBy;
use vendetta_agents::agents::teams;
use vendetta_protocol::{
    conversation_identity,
    rpc::homes::{
        AgentMoved, ChatFile, ChatHome, ChatStands, ChatStood, ChatTaken, ChatTakes, HomeAsked,
        HomeMove, HomeStands, HomeState, MoveAgent, MoveStop, MoveWaiting, TakeWaiting,
        WaitingTaken,
    },
    worker_identity,
};

const ANSWER: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) fn move_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let asked: MoveAgent = serde_json::from_value(arguments)?;
    let for_manager = may_move(control, &asked.agent)?;
    let own = vendetta_base::enrollment::worker_id()
        .context("A chat moves between computers that joined a coordinator")?;
    let chat = match worker_identity(&asked.agent) {
        Some(_) => asked.agent.clone(),
        None => vendetta_protocol::worker_key(&own, &asked.agent)
            .context("agent takes a conversation's key")?,
    };
    let provider = worker_identity(&chat)
        .and_then(|(_, key)| conversation_identity(key))
        .context("unsupported: a chat in a sandbox, or a person's, does not move")?
        .0;
    let stands =
        |method: &str, params: Value| vendetta_base::link::ask_coordinator(method, params, ANSWER);
    let how = || -> Result<HomeStands> {
        let asked = HomeAsked { chat: chat.clone() };
        let answer = stands("home_stands", serde_json::to_value(asked)?)?;
        Ok(serde_json::from_value(answer)?)
    };
    if let Some(to) = asked.to {
        let stood = how()?;
        let active = stood
            .home
            .as_ref()
            .is_some_and(|home| home.state != HomeState::Settled);
        if asked.only_moving && !active {
            return Ok(serde_json::to_value(AgentMoved {
                agent: asked.agent,
                computer: stood.name,
                state: stood.home.map(|home| home.state),
                waiting: stood.waiting,
                trouble: stood.trouble,
            })?);
        }
        let workers = crate::worker::coordinator::workers().workers;
        let to = workers
            .into_iter()
            .find(|worker| worker.name == to)
            .with_context(|| format!("worker_unreachable: no computer is named {to}"))?;
        let home = stood.home;
        let giving_up = home
            .as_ref()
            .is_some_and(|home| home.state != HomeState::Settled && home.place() == to.id);
        if !giving_up {
            ensure!(
                crate::worker::moves::moves(provider),
                "unsupported: a {provider} chat can't go on on another computer yet"
            );
            crate::worker::moves::ensure_coordinator_moves()?;
        }
        let update_waiting = home
            .as_ref()
            .is_some_and(|home| home.home == to.id && home.state == HomeState::Waiting)
            && (asked.stop == Some(MoveStop::Now) || asked.knowing.is_some());
        // Asked again, as after an answer that was lost, it is that move.
        if home.as_ref().is_none_or(|home| home.home != to.id) || update_waiting {
            let asked = HomeMove {
                chat: chat.clone(),
                to: to.id,
                term: home.map_or(1, |home| home.term),
                knowing: asked.knowing,
                project: asked.project,
                for_manager,
                stop: asked.stop,
            };
            let _: ChatHome =
                serde_json::from_value(stands("home_move", serde_json::to_value(asked)?)?)?;
        }
    }
    let how = how()?;
    Ok(serde_json::to_value(AgentMoved {
        agent: asked.agent,
        computer: how.name,
        state: how.home.map(|home| home.state),
        waiting: how.waiting,
        trouble: how.trouble,
    })?)
}

/// How a chat of this computer's stands right now, asked by the coordinator alone: what it was told
/// last may be some seconds old, and the last words not in its copy yet.
pub(super) fn chat_stands(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.is_coordinator_link() && control.is_linked_owner(),
        "chat_stands is the coordinator's link's"
    );
    let ChatStands { agent } = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(chat_stands_local(
        control, &agent, None, false,
    )?)?)
}

/// Whether a chat of another computer's can go on here, asked by the coordinator alone before
/// anything is stopped there: whatever is known ahead is refused now.
pub(super) fn chat_takes(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.is_coordinator_link() && control.is_linked_owner(),
        "chat_takes is the coordinator's link's"
    );
    let ChatTakes { agent, state } = serde_json::from_value(arguments)?;
    let (provider, session) = conversation_identity(&agent).context("It names no conversation")?;
    ensure!(
        crate::worker::moves::moves(provider),
        "unsupported: a {provider} chat can't go on on another computer yet"
    );
    vendetta_agents::agents::harnesses::launchable(Some(provider))?;
    if let Some(program) = vendetta_agents::agents::harnesses::unfound(provider) {
        bail!(
            "unsupported: {}",
            vendetta_agents::agents::harnesses::lacks(provider, &program)
        );
    }
    conversation::inbox::ensure_can_be_told(provider, session)?;
    end_outdated(control, &agent)?;
    (vendetta_agents::agents::harness_link::held(provider)?.get())
        .takes_session(session, state.as_ref())?;
    Ok(serde_json::to_value(ChatTaken { takes: true })?)
}

/// Inspects how `agent` stands on this worker and, when `stop` is set, stops a running agent if
/// allowed (`WhenDone` only when safely idle; `Now` even while working).
pub(crate) fn chat_stands_local(
    control: &mut Control,
    agent: &str,
    stop: Option<MoveStop>,
    for_manager: bool,
) -> Result<ChatStood> {
    // An agent missing from a list that is not whole yet would pass for one that ended.
    crate::control::server::ensure_listed()?;
    let (mut waiting, running) = live_waiting(control, agent)?;
    // When nothing is to be stopped yet, return early without scanning files or history.
    if stop == Some(MoveStop::WhenDone) && waiting.is_some() {
        return Ok(ChatStood {
            files: Vec::new(),
            launch: None,
            state: None,
            kept: false,
            declared: false,
            master: false,
            runs: true,
            waiting,
        });
    }
    let kept_now = || -> Result<bool> {
        let kept = vendetta_agents::agents::kept::checked().map_err(anyhow::Error::msg)?;
        let runs_recorded = history::recorded(agent);
        Ok(kept.contains(agent)
            || runs_recorded
                .iter()
                .any(|run| kept.contains(&run.process())))
    };
    let declared = vendetta_agents::agents::bindings::is_declared(agent, "");
    let master = control.master_conversation(agent)?;
    let kept = kept_now()?;
    if let Some(stop) = stop {
        // Check `master`, `declared`, and `kept` (with who began the move) BEFORE stopping.
        ensure!(!master, "The Master is never moved");
        ensure!(
            !declared,
            "declared: its project's vendetta.toml says where it runs"
        );
        ensure!(
            !for_manager || !kept,
            "owner_only: The owner keeps this chat, so only they move it"
        );
        let should_stop = match stop {
            MoveStop::Now => true,
            MoveStop::WhenDone => waiting.is_none(),
        };
        if should_stop {
            stop_running_for_move(control, agent, &running, stop == MoveStop::Now)?;
        }
        waiting = live_waiting(control, agent)?.0;
    }
    // Call `files_now` before `sync_now` so both the log reader and file copier wake in order.
    let files = vendetta_agents::agents::message_log::files_now(agent)?;
    if stop.is_some() {
        vendetta_agents::agents::message_log::sync_now(agent);
    }
    let last = last_run(agent);
    let launch = last.map(|run| vendetta_agents::agents::launch::of_ended(&run));
    let state = files.state;
    let files = files.files.into_iter().map(|file| ChatFile {
        name: file.name,
        size: file.size,
        modified: file.modified,
    });
    // Asked last: one that started meanwhile runs.
    let runs = control.runs_now(agent)?;
    Ok(ChatStood {
        files: files.collect(),
        launch: launch.transpose().unwrap_or_else(|error| {
            eprintln!("What a chat that moves was started with can't be told: {error:#}");
            None
        }),
        state,
        kept,
        declared,
        master,
        runs,
        waiting: if runs { waiting } else { None },
    })
}

/// Has no agent of `conversation` run here before it comes to this computer: one that stayed while
/// its chat went on elsewhere would write on beside what is put here. One that Vendetta started is
/// ended when it rests and the chat is known to live elsewhere. One that works, or that someone
/// opened in a terminal, is its owner's to close, by the command, as the apps show the chat where it
/// lives.
pub(crate) fn end_outdated(control: &mut Control, conversation: &str) -> Result<()> {
    // An agent missing from a list that is not whole yet would pass for one that ended.
    crate::control::server::ensure_listed()?;
    let here = vendetta_projects::projects::registry::me();
    let refuses = |entry: &Value, does: &str, first: &str| {
        let key = entry["process_key"].as_str().unwrap_or_default();
        anyhow::anyhow!(
            "chat_runs: An agent of this chat {does} on {here}. {first} there \
             (`vendetta agent close {key}`), then try again"
        )
    };
    let (waiting, running) = live_waiting(control, conversation)?;
    for entry in &running {
        let Some(id) = entry["id"].as_str() else {
            continue;
        };
        let by_hand = control.controllable(id).is_ok_and(|(pane, agent)| {
            !agent.headless && !pane.is_some_and(|pane| pane.managed_project.is_some())
        });
        if by_hand {
            return Err(refuses(entry, "is open in a terminal", "Close it"));
        }
    }
    if let Some(entry) = running.first() {
        if waiting.is_some() {
            return Err(refuses(entry, "still works", "Let it finish, or stop it"));
        }
        // As far as this computer was told the chat lives here, so the agent may be no outdated one.
        if vendetta_agents::agents::homes::elsewhere(conversation).is_none() {
            return Err(refuses(entry, "is still open", "Close it"));
        }
        stop_running_for_move(control, conversation, &running, false)?;
    }
    ensure!(
        !control.runs_now(conversation)?,
        "chat_runs: An agent of this chat still runs on {here}. Stop it there, then try again"
    );
    Ok(())
}

/// What a live agent of `conversation` is doing right now, using the same rules as `restart.rs`
/// and `idle_target`: `None` if safely idle or exited, `Some(Turn)` if in a turn, question,
/// approval, starting, `Unknown`, or anything it cannot inspect, `Some(Background)` if background
/// work runs after a turn.
fn live_waiting(
    control: &mut Control,
    conversation: &str,
) -> Result<(Option<MoveWaiting>, Vec<Value>)> {
    let live = control.call_local("list_agents", json!({}))?;
    let running: Vec<Value> = live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["conversation_key"] == conversation)
        .cloned()
        .collect();
    let mut found_background = false;
    for entry in &running {
        let Some(id) = entry["id"].as_str() else {
            return Ok((Some(MoveWaiting::Turn), running));
        };
        match control.idle_for_move(id)? {
            Some(MoveWaiting::Turn) => return Ok((Some(MoveWaiting::Turn), running)),
            Some(MoveWaiting::Background) => found_background = true,
            None => {}
        }
    }
    Ok((found_background.then_some(MoveWaiting::Background), running))
}

/// Stops all live agents of `conversation` for a move.
fn stop_running_for_move(
    control: &mut Control,
    conversation: &str,
    running: &[Value],
    now: bool,
) -> Result<bool> {
    let mut stopped_any = false;
    for entry in running {
        let ended = || {
            let process = entry["process_key"]
                .as_str()
                .and_then(vendetta_protocol::process_identity);
            process.is_some_and(|(_, _, pid, start)| history::process_exited(pid, start))
        };
        if ended() {
            continue;
        }
        let Some(id) = entry["id"].as_str() else {
            continue;
        };
        let closed = control.close_agent_for_move(id, conversation, now)?;
        if closed.terminated || ended() {
            stopped_any = true;
        }
    }
    Ok(stopped_any)
}

/// The run of the conversation that this computer recorded last.
pub(crate) fn last_run(key: &str) -> Option<history::Entry> {
    let runs = history::recorded(key).into_iter();
    runs.max_by_key(|run| run.updated_ms)
}

/// Saves a message that waited where the chat was before, as that computer hands it on.
pub(super) fn take_waiting(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.is_coordinator_link() && control.is_linked_owner(),
        "take_waiting is the coordinator's link's"
    );
    let asked: TakeWaiting = serde_json::from_value(arguments)?;
    conversation::inbox::take_waiting(&asked)?;
    Ok(serde_json::to_value(WaitingTaken { saved: true })?)
}

/// Refuses whoever may not delete the chat; whether its manager asks.
fn may_move(control: &mut Control, key: &str) -> Result<bool> {
    ensure!(
        !vendetta_base::settings::person::is_person(),
        "owner_only: a person's chats stay on their computer"
    );
    ensure!(
        !vendetta_agents::agents::bindings::is_declared(key, ""),
        "declared: its project's vendetta.toml says where it runs"
    );
    // The coordinator asks this again of the chat's own computer, which alone knows it now.
    let kept = || vendetta_agents::agents::kept::checked().map_err(anyhow::Error::msg);
    let not_kept = || -> Result<bool> {
        ensure!(
            !kept()?.contains(key),
            "owner_only: The owner keeps this chat, so only they move it"
        );
        Ok(true)
    };
    let caller = match control.called_by()? {
        CalledBy::Owner => {
            // Over a link every call is the owner's: who is behind it is asked where it was made.
            control.require_linked_owner("move_agent")?;
            return match control.decides_for_owner() {
                true => Ok(false),
                false => not_kept(),
            };
        }
        CalledBy::Agent(caller) => caller,
        CalledBy::Unlisted(why) | CalledBy::Other(why) => {
            bail!("owner_only: only the owner or an agent's manager moves it: {why}")
        }
    };
    let teams = teams::current();
    ensure!(
        teams.manages(&caller, key),
        "owner_only: a manager moves only members of its own team"
    );
    ensure!(
        teams.managers_of(key).len() == 1,
        "owner_only: another manager leads it too"
    );
    not_kept()
}
