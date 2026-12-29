//! `move_agent`: a chat goes on at another of the owner's computers, or says how that stands. Who
//! may delete a chat may move it, and it is asked here, before the coordinator hears of it: from
//! there on nobody can tell who asked.

use super::*;
use crate::control::methods::auth::CalledBy;
use vendetta_agents::agents::teams;
use vendetta_protocol::{
    conversation_identity,
    rpc::homes::{
        AgentMoved, ChatFile, ChatHome, ChatStands, ChatStood, HomeAsked, HomeMove, HomeStands,
        HomeState, MoveAgent, TakeWaiting, WaitingTaken,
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
        let moving = stood
            .home
            .as_ref()
            .is_some_and(|home| home.state == HomeState::Moving);
        if asked.only_moving && !moving {
            return Ok(serde_json::to_value(AgentMoved {
                agent: asked.agent,
                computer: stood.name,
                state: stood.home.map(|home| home.state),
                trouble: stood.trouble,
            })?);
        }
        ensure!(
            crate::worker::moves::moves(provider),
            "unsupported: a {provider} chat can't go on on another computer yet"
        );
        crate::worker::moves::ensure_coordinator_moves()?;
        let workers = crate::worker::coordinator::workers().workers;
        let to = workers
            .into_iter()
            .find(|worker| worker.name == to)
            .with_context(|| format!("worker_unreachable: no computer is named {to}"))?;
        let home = stood.home;
        // Asked again, as after an answer that was lost, it is that move.
        if home.as_ref().is_none_or(|home| home.home != to.id) {
            let asked = HomeMove {
                chat: chat.clone(),
                to: to.id,
                term: home.map_or(1, |home| home.term),
                knowing: asked.knowing,
                project: asked.project,
                for_manager,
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
    // An agent missing from a list that is not whole yet would pass for one that ended.
    crate::control::server::ensure_listed()?;
    let kept = vendetta_agents::agents::kept::checked().map_err(anyhow::Error::msg)?;
    let runs = history::recorded(&agent);
    let kept = kept.contains(&agent) || runs.iter().any(|run| kept.contains(&run.process()));
    let files = vendetta_agents::agents::message_log::files_now(&agent)?;
    let last = last_run(&agent);
    let launch = last.map(|run| vendetta_agents::agents::launch::of_ended(&run));
    let files = files.into_iter().map(|file| ChatFile {
        name: file.name,
        size: file.size,
        modified: file.modified,
    });
    Ok(serde_json::to_value(ChatStood {
        files: files.collect(),
        launch: launch.transpose().unwrap_or_else(|error| {
            eprintln!("What a chat that moves was started with can't be told: {error:#}");
            None
        }),
        kept,
        declared: vendetta_agents::agents::bindings::is_declared(&agent, ""),
        master: control.master_conversation(&agent)?,
        // Asked last: one that started meanwhile runs.
        runs: control.runs_now(&agent)?,
    })?)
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
