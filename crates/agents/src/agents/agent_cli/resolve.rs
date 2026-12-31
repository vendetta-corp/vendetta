//! Resolving agent and conversation keys, resuming exited conversations for
//! input, and querying project/provider defaults from the worker.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use vendetta_protocol::InputBlockReason;
use vendetta_protocol::rpc::{agents::LaunchOptions, projects::ListProjects};
use vendetta_protocol_rt::Client;

/// Which agents a reference may name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Live,
    /// Live, else an entry of the history.
    Conversation,
    /// An exited entry of the history.
    Exited,
}

/// [`named`], as this process's worker or sandbox lists its agents.
pub(crate) fn listed_key(reference: &str) -> Result<&str> {
    ensure!(
        !reference.trim().is_empty(),
        "Name an agent by its process_key or conversation_key"
    );
    let sandbox = vendetta_instance::var(vendetta_protocol::SANDBOX_ENV).ok();
    named(
        reference,
        vendetta_base::enrollment::worker_id().as_deref(),
        sandbox.as_deref(),
    )
}

/// `reference` as worker `own`, or the worker inside `sandbox`, lists it. A
/// key read elsewhere, as an @mention in a message carries it, names this
/// worker's own agent with the worker and the sandbox it runs in around it.
pub(super) fn named<'a>(
    reference: &'a str,
    own: Option<&str>,
    sandbox: Option<&str>,
) -> Result<&'a str> {
    use vendetta_protocol::{peer_identity, sandbox_identity, worker_identity};
    let Some(sandbox) = sandbox else {
        return Ok(match worker_identity(reference) {
            Some((worker, key)) if own == Some(worker) => key,
            _ => reference,
        });
    };
    // A sandbox knows no worker's id, its host's either, nor by what name a
    // person it is shared with knows its owner: a session lists in it or
    // does not.
    let elsewhere = worker_identity(reference)
        .or_else(|| peer_identity(reference))
        .map(|(_, key)| key);
    match sandbox_identity(elsewhere.unwrap_or(reference)) {
        Some((name, key)) if name == sandbox => Ok(key),
        None if elsewhere.is_none() => Ok(reference),
        _ => bail!("That agent runs outside this sandbox, whose agents reach only one another"),
    }
}

/// Whether `reference` is a key of the listed `entry`: one of now, or one that its conversation had at
/// another computer before it moved.
fn names(entry: &Value, reference: &str) -> bool {
    let conversation = |key: &str| {
        let own = vendetta_protocol::worker_identity(key).map_or(key, |(_, own)| own);
        vendetta_protocol::conversation_identity(own).is_some()
    };
    let earlier = || {
        let mut early = entry["early_keys"].as_array().into_iter().flatten();
        early.any(|key| key == reference)
    };
    entry["process_key"] == reference
        || entry["conversation_key"] == reference
        || (conversation(reference) && earlier())
}

/// The handle, valid on this connection only, of the one agent or history
/// entry whose process_key or conversation_key is `reference`.
pub(super) fn resolve(client: &Client, reference: &str, scope: Scope) -> Result<Value> {
    resolve_entry(client, reference, scope).map(|(id, _)| id)
}

/// [`resolve_listed`]'s handle and conversation_key.
pub(super) fn resolve_entry(
    client: &Client,
    reference: &str,
    scope: Scope,
) -> Result<(Value, String)> {
    let entry = resolve_listed(client, reference, scope)?;
    let conversation = entry["conversation_key"].as_str().unwrap_or_default();
    Ok((entry["id"].clone(), conversation.to_owned()))
}

/// [`resolve`], for a typed request.
pub(super) fn resolve_id(client: &Client, reference: &str, scope: Scope) -> Result<String> {
    handle(resolve(client, reference, scope)?)
}

/// A listed handle, for a typed request.
pub(super) fn handle(id: Value) -> Result<String> {
    id.as_str()
        .map(str::to_owned)
        .context("Invalid agent handle")
}

/// The entry [`resolve`]'s handle is of.
fn resolve_listed(client: &Client, reference: &str, scope: Scope) -> Result<Value> {
    let reference = listed_key(reference)?;
    let matching = |entries: &Value, exited_only: bool| -> Vec<Value> {
        entries
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| !exited_only || entry["exited"] == true)
            .filter(|entry| names(entry, reference))
            .filter(|entry| entry.get("id").is_some())
            .cloned()
            .collect()
    };
    let mut found = Vec::new();
    if scope != Scope::Exited {
        found = matching(&client.call("list_agents", json!({}))?["agents"], false);
    }
    if found.is_empty() && scope != Scope::Live {
        let history = client.call("list_history", json!({"limit": 2000}))?;
        found = matching(&history["entries"], scope == Scope::Exited);
    }
    // Past the week the history lists, a conversation is still found by its key.
    if found.is_empty() && scope != Scope::Live {
        let history = conversation_history(client, reference)?;
        found = matching(&history["entries"], scope == Scope::Exited);
    }
    // In the worker's words, which a sandbox's update takes for resumed.
    if found.is_empty() && scope == Scope::Exited {
        let live = client.call("list_agents", json!({}))?;
        ensure!(
            matching(&live["agents"], false).is_empty(),
            "Conversation is already running"
        );
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!(match scope {
            Scope::Live =>
                "No live agent has that process_key or conversation_key; see `vendetta agent list`",
            Scope::Conversation =>
                "No live agent or recorded conversation has that key; see `vendetta agent history`",
            Scope::Exited => "No exited conversation has that key; see `vendetta agent history`",
        }),
        count => bail!("{count} agents have that key; name one by its process_key"),
    }
}

/// The history of the one conversation `reference` keys, of any age; none
/// for a reference too long to be a key.
fn conversation_history(client: &Client, reference: &str) -> Result<Value> {
    if reference.len() > 8192 {
        return Ok(json!({"entries": []}));
    }
    client.call("list_history", json!({"conversation_key": reference}))
}

/// What `send` names, as it is listed: a live agent, else its exited conversation.
pub(super) enum Target {
    Live(Value),
    Exited(Value),
}

pub(super) fn live_or_exited(client: &Client, reference: &str) -> Result<Target> {
    match resolve_listed(client, reference, Scope::Live) {
        Ok(agent) => return Ok(Target::Live(agent)),
        Err(error) if vendetta_protocol_rt::uncertain(&error) => return Err(error),
        Err(_) => {}
    }
    let reference = listed_key(reference)?;
    let exited = |history: &Value| -> Vec<Value> {
        history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["exited"] == true)
            .filter(|entry| names(entry, reference))
            .cloned()
            .collect()
    };
    let mut found = exited(&client.call("list_history", json!({"limit": 2000}))?);
    // Past the week the history lists, a conversation is still found by its key.
    if found.is_empty() {
        let history = conversation_history(client, reference)?;
        found = exited(&history);
        let runs = |entry: &Value| entry["exited"] == false;
        if found.is_empty()
            && (history["entries"].as_array()).is_some_and(|entries| entries.iter().any(runs))
        {
            return listed_soon(client, reference).map(Target::Live);
        }
    }
    // A message may have started its chat again, as another process.
    if found.is_empty() {
        let gone = client.call("process_gone", json!({"process_key": reference}))?;
        if let Some(conversation) = gone["conversation_key"].as_str() {
            return live_or_exited(client, conversation);
        }
    }
    match found.len() {
        0 => bail!(
            "No live agent or exited conversation has that key; see `vendetta agent list` and `vendetta agent history`"
        ),
        1 => Ok(Target::Exited(found.remove(0))),
        count => bail!("{count} conversations have that key; name one by its process_key"),
    }
}

/// How long an agent that runs may take to be listed once its worker, which may
/// have just started, had its [`vendetta_protocol::starting_limit`].
const LISTED_SOON: Duration = Duration::from_secs(5);

/// The live agent `reference` names, which runs, once it is listed.
fn listed_soon(client: &Client, reference: &str) -> Result<Value> {
    let until = Instant::now()
        + vendetta_protocol::starting_limit()
        + vendetta_protocol::scaled(LISTED_SOON);
    loop {
        match resolve_listed(client, reference, Scope::Live) {
            Ok(agent) => return Ok(agent),
            Err(error) if vendetta_protocol_rt::uncertain(&error) => return Err(error),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(250)),
            Err(_) => bail!("That agent runs where Vendetta can't see it, so nothing was sent"),
        }
    }
}

/// The live agent `wait` names: an exited one a message just sent starts is waited for, `within` at
/// most.
pub(super) fn live_within(client: &Client, reference: &str, within: Duration) -> Result<Value> {
    let until = Instant::now() + within;
    let mut reference = reference.to_owned();
    loop {
        match live_or_exited(client, &reference)? {
            Target::Live(agent) => return Ok(agent["id"].clone()),
            Target::Exited(entry) if Instant::now() < until => {
                // It starts as another process of the same conversation.
                if let Some(key) = entry["conversation_key"]
                    .as_str()
                    .filter(|key| !key.is_empty())
                {
                    reference = key.to_owned();
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Target::Exited(_) => bail!("That agent has exited, and did not start in time"),
        }
    }
}

/// How long a send whose answer was lost is asked for again: a worker that restarts is back by then.
const ASKED_AGAIN: Duration = Duration::from_secs(60);

/// Whether a send that failed with `error` may have been taken: this connection was lost, or the
/// computer it went through, or the agent's own, says that it can't tell.
fn lost(error: &anyhow::Error) -> bool {
    // A worker answers in words alone: `worker_uncertain`, or its request ledger's.
    vendetta_protocol_rt::uncertain(error) || format!("{error:#}").contains("uncertain")
}

/// Sends `text` to `target`, whose computer saves the message before it answers, and resumes an
/// exited conversation for it. When the answer is lost it is asked for again over a connection
/// `connect` makes, under the same id, which sends nothing twice.
pub(super) fn send_saved(
    client: &Client,
    connect: impl Fn() -> Result<Client>,
    target: &Value,
    text: &str,
) -> Result<Value> {
    let request = vendetta_protocol_rt::process::uuid()?;
    let send = |client: &Client, target: &Value| {
        client.call(
            "send_message",
            json!({"id": target["id"], "text": text, "request": request}),
        )
    };
    let lost = match send(client, target) {
        Err(error) if lost(&error) => error,
        answer => return answer,
    };
    let key = target["conversation_key"].as_str().unwrap_or_default();
    let until = Instant::now() + vendetta_protocol::scaled(ASKED_AGAIN);
    loop {
        std::thread::sleep(vendetta_protocol::scaled(Duration::from_millis(500)));
        let again = connect().and_then(|client| {
            let (Target::Live(target) | Target::Exited(target)) = live_or_exited(&client, key)?;
            // Only where it is saved is it known by its id.
            ensure!(
                target["saves_messages"] == true,
                "The agent's computer does not save its messages now"
            );
            send(&client, &target)
        });
        match again {
            Ok(sent) => return Ok(sent),
            Err(error) if Instant::now() >= until => {
                return Err(vendetta_protocol_rt::Uncertain(format!(
                    "{lost:#}; asked again under its id: {error:#}"
                ))
                .into());
            }
            Err(_) => {}
        }
    }
}

/// Says of a message that was taken and waits that nothing is left to do.
pub(super) fn explain_waiting(sent: &mut Value) {
    if sent["submitted"] != true || sent["delivery"] != "waiting" || sent["message"].is_string() {
        return;
    }
    let why = match sent["reason"].as_str() {
        Some("ended") => "Vendetta starts the agent for it".to_owned(),
        Some(reason) => format!("it waits: {}", InputBlockReason::words(reason)),
        None => "it waits for the agent to take it".to_owned(),
    };
    sent["message"] = json!(format!(
        "Sent and saved; {why}. The agent gets it by itself: don't send it again."
    ));
}

/// How long a resumed conversation has to take input.
pub(super) const RESUME_READY: Duration = Duration::from_secs(120);

/// Resumes an exited conversation, once, and returns the new process's handle
/// once it takes input. Every refusal and failure sends nothing; a resume
/// that may have started is never asked again, and the prompt is never sent
/// to anything but the new process of exactly this conversation.
pub(super) fn resume_for_input(
    client: &Client,
    entry: &Value,
    deadline: Duration,
) -> Result<Value> {
    let id = entry["id"].clone();
    let key = entry["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .context("The exited conversation has no conversation_key; resume it locally")?
        .to_owned();
    let previous = entry["process_key"].clone();
    let provider = entry["provider"].clone();
    ensure!(
        entry["resumed"] != true,
        "That conversation was already resumed; send to its new process (`vendetta agent list`)"
    );
    let receipt = client.call("resume_agent", json!({ "id": id })).context(
        "Resuming the exited conversation failed; the message was not sent. \
         Check `vendetta agent list` before trying again",
    )?;
    let started = Instant::now();
    loop {
        let agents = client.call("list_agents", json!({}))?;
        let matching: Vec<&Value> = agents["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|agent| agent["conversation_key"] == key.as_str())
            .collect();
        if let [agent] = matching.as_slice()
            && agent["process_key"] != previous
        {
            ensure!(
                agent["provider"] == provider && resumed_by(&receipt, &key, agent),
                "The resumed process differs from its launch; the message was not sent"
            );
            ensure!(
                agent["question_pending"] != true && agent["state"] != "approval",
                "The resumed conversation asks a question or waits for approval; the message was not sent"
            );
            let checked = client.call(
                "read_agent",
                json!({"id": agent["id"], "lines": 1, "check_input": true}),
            )?;
            if checked["input_ready"] == true && checked["input_blocked_reason"].is_null() {
                return Ok(agent["id"].clone());
            }
            if let Some(reason @ ("approval" | "question_pending")) =
                checked["input_blocked_reason"].as_str()
            {
                bail!(
                    "The resumed conversation is blocked; the message was not sent. {}",
                    InputBlockReason::words(reason)
                );
            }
        }
        ensure!(
            matching.len() <= 1,
            "The resumed conversation is ambiguous; the message was not sent"
        );
        ensure!(
            started.elapsed() < deadline,
            "The conversation resumed but did not take input in time; the message was not sent. \
             Send it again once `vendetta agent list` shows it ready"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Whether `agent` is the process `resume_agent`'s receipt launched, as the
/// app's send checks it: a sandbox's by its sandbox and the process the
/// receipt names (its server and pane are the host's attach pane), a host
/// one by its exact server and pane, which another worker's agent has listed
/// under `worker`.
pub(super) fn resumed_by(receipt: &Value, key: &str, agent: &Value) -> bool {
    match vendetta_protocol::sandbox_identity(vendetta_protocol::on_its_worker(key)) {
        Some((sandbox, _)) => {
            receipt["sandbox"]["name"] == sandbox
                && agent["sandbox"]["name"] == sandbox
                && receipt["process_key"]
                    .as_str()
                    .is_none_or(|process| agent["process_key"] == process)
        }
        None => {
            let (terminal, session) = match &agent["worker"] {
                Value::Null => (agent, "tmux_session_id"),
                worker => (worker, "session"),
            };
            agent["sandbox"].is_null()
                && receipt["server_key"]
                    .as_str()
                    .is_some_and(|server| agent["server_key"] == server)
                && receipt["target"].as_str().is_some_and(|target| {
                    format!(
                        "{}:{}.{}",
                        terminal[session].as_str().unwrap_or_default(),
                        terminal["window"].as_str().unwrap_or_default(),
                        terminal["pane"].as_str().unwrap_or_default()
                    ) == target
                })
        }
    }
}

/// The checkout here a start in the project named `name` takes, as the
/// worker lists it: the main checkout over a worktree. None for a name no
/// record has, such as a session label.
pub(super) fn checkout_here(client: &Client, name: &str) -> Result<Option<PathBuf>> {
    Ok(client
        .request(&ListProjects {})?
        .projects
        .into_iter()
        .find(|listed| !listed.record.chats && listed.record.name == name)
        .and_then(|listed| listed.checkout_here().map(PathBuf::from)))
}

/// The id of the project named `name`; none for a name no record has.
pub(super) fn project_id(client: &Client, name: &str) -> Result<Option<String>> {
    Ok(client
        .request(&ListProjects {})?
        .projects
        .into_iter()
        .find(|listed| !listed.record.chats && listed.record.name == name)
        .map(|listed| listed.record.id))
}

/// `[harnesses] default` as the worker reads it: this process never loads
/// the harness settings, so its own reading falls to the first launchable.
pub(super) fn default_provider(client: &Client) -> Result<String> {
    Ok(client.request(&LaunchOptions {})?.default_provider)
}

/// The conversation_key of the one live agent or recorded conversation whose
/// process_key or conversation_key is `reference`: what teams name.
pub(super) fn conversation(client: &Client, reference: &str) -> Result<String> {
    let reference = listed_key(reference)?;
    let live = client.call("list_agents", json!({}))?;
    let history = client.call("list_history", json!({"limit": 2000}))?;
    let mut found: Vec<String> = live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["entries"].as_array().into_iter().flatten())
        .filter(|entry| names(entry, reference))
        .filter_map(|entry| entry["conversation_key"].as_str().map(str::to_owned))
        .collect();
    if found.is_empty() && in_team(&client.call("teams", json!({}))?, reference) {
        // One that never took a prompt is in no listing once it ended, only in its team.
        found.push(reference.to_owned());
    }
    found.sort();
    found.dedup();
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => bail!(
            "No live agent or recorded conversation has that key; see `vendetta agent history`"
        ),
        count => bail!("{count} conversations have that key; name one by its conversation_key"),
    }
}

/// Whether `teams`, the `teams` listing, names `key` as a manager or member.
pub(super) fn in_team(teams: &Value, key: &str) -> bool {
    teams["teams"].as_array().into_iter().flatten().any(|team| {
        team["manager"] == key
            || team["members"]
                .as_array()
                .is_some_and(|members| members.iter().any(|member| member == key))
    })
}

/// [`listed_key`] of each, for a call whose worker finds the agents itself.
pub(super) fn listed_keys(references: &[String]) -> Result<Vec<String>> {
    references
        .iter()
        .map(|reference| listed_key(reference).map(str::to_owned))
        .collect()
}

pub(super) fn conversations(client: &Client, references: &[String]) -> Result<Vec<String>> {
    references
        .iter()
        .map(|reference| conversation(client, reference))
        .collect()
}
