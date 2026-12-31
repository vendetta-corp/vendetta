//! Dispatching `vendetta agent` and `vendetta service` CLI commands over the
//! worker control socket.

use super::format::{
    json_argument, object, plan, stdin, typed, with_denials, with_links, without_handles,
};
use super::resolve::{
    RESUME_READY, Scope, Target, checkout_here, conversation, conversations, default_provider,
    explain_waiting, handle, listed_key, listed_keys, live_or_exited, live_within, project_id,
    resolve, resolve_entry, resolve_id, resume_for_input, send_saved,
};
use super::{Command, CreateArgs, PlanAction, ServiceCommand};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};
use vendetta_protocol::reference;
use vendetta_protocol::rpc::{
    Request,
    agents::{
        AgentCommands, AgentInfo, CloseAgent, Conversation, LaunchOptions, ListAgents, ListHistory,
        ListTmuxSessions, ReadAgent, RenameAgent, RestartAgent,
    },
    conversation::{
        AgentPlan, InterruptAgent, ReadAgentHistory, ReadAgentMessages, ReadAgentQuestion,
        ReadAgentTodos, SetAgentPlan,
    },
    deletions::AutoDeletePlan,
    homes::{MoveAgent, MoveStop},
    launch::ResumeAgent,
    projects::HOST,
    teams::{
        AssignAgents, DeleteAgent, EphemeralAgents, KeepAgents, MuteAgents, ReleaseAgents,
        SetManagers, SetTeamChoice, SetTeamUpdates, Team, Teams,
    },
};
use vendetta_protocol_rt::Client;

fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
}

/// `vendetta agent`: prints the core's JSON reply. Exits 1 on an error or a
/// refusal, 2 when the outcome is uncertain.
pub fn command(command: Command) -> Result<()> {
    if let Command::Key = command {
        let reply = worker()?.request(&vendetta_protocol::rpc::alerts::AgentKey {})?;
        println!("{}", reply.conversation_key);
        return Ok(());
    }
    let result = worker().and_then(|client| run(&client, command));
    finish(result)
}

/// `vendetta service`: the services plugins serve, through the worker.
pub fn service(command: ServiceCommand) -> Result<()> {
    let result = match command {
        ServiceCommand::List => worker().and_then(|client| client.call("services", json!({}))),
        ServiceCommand::Call {
            service,
            method,
            args,
        } => json_argument(args.as_deref(), "{}").and_then(|args| {
            ensure!(args.is_object(), "ARGS must be a JSON object");
            worker()?.call(
                "service_call",
                json!({"service": service, "method": method, "args": args}),
            )
        }),
    };
    finish(result)
}

pub(crate) fn finish(result: Result<Value>) -> Result<()> {
    match result {
        Ok(value) => {
            println!("{}", serde_json::to_string_pretty(&value)?);
            if value["rejected"] == true {
                std::process::exit(1);
            }
            Ok(())
        }
        Err(error) if vendetta_protocol_rt::uncertain(&error) => {
            eprintln!(
                "vendetta: {error:#}\nThe outcome is uncertain: the worker may have acted. Inspect before trying again."
            );
            std::process::exit(2);
        }
        Err(error) => Err(error),
    }
}

/// Conversations whose title, project, folder, or key holds `text`, or that a
/// reference link names: the live ones as `list` gives them, then exited
/// ones from the history.
fn find(client: &Client, text: &str, limit: Option<usize>) -> Result<Value> {
    let reference = reference::parse(text);
    let own = vendetta_base::enrollment::worker_id();
    ensure!(!text.trim().is_empty(), "Name something to find");
    let needle = listed_key(text.trim())?.to_lowercase();
    let matches = |entry: &Value| -> bool {
        let key = entry["conversation_key"].as_str().unwrap_or_default();
        if let Some(reference) = &reference {
            return reference::names_entry(entry, own.as_deref(), &reference.hash);
        }
        let title = entry["title"].as_str().unwrap_or_default();
        // A harness's status mark leads some titles: `✳ Fix login`.
        let title = title.trim_start_matches(|ch: char| !ch.is_alphanumeric());
        [
            title,
            entry["project"].as_str().unwrap_or_default(),
            entry["project_name"].as_str().unwrap_or_default(),
            entry["cwd"].as_str().unwrap_or_default(),
            key,
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(&needle))
    };
    let live = serde_json::to_value(client.request(&ListAgents {})?)?;
    let history = serde_json::to_value(client.request(&ListHistory {
        limit: Some(limit.unwrap_or(2000)),
        ..ListHistory::default()
    })?)?;
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for entry in live["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(history["entries"].as_array().into_iter().flatten())
    {
        let key = entry["conversation_key"].as_str().unwrap_or_default();
        if matches(entry) && (key.is_empty() || seen.insert(key.to_owned())) {
            found.push(entry.clone());
        }
    }
    let mut value = json!({ "matches": found });
    without_handles(&mut value);
    with_links(&mut value, None);
    Ok(value)
}

/// How often a launch that clones first asks whether the clone is done.
const CLONE_POLL: std::time::Duration = std::time::Duration::from_secs(1);

pub(super) fn run(client: &Client, command: Command) -> Result<Value> {
    // The conversation whose final replies the result lists, for their links.
    let mut replies = None;
    let (method, arguments) = match command {
        Command::List => typed(ListAgents {})?,
        Command::CheckLinks => {
            let mut text = String::new();
            std::io::Read::take(std::io::stdin(), 256 * 1024).read_to_string(&mut text)?;
            ("check_links", json!({ "text": text }))
        }
        Command::Key => typed(vendetta_protocol::rpc::alerts::AgentKey {})?,
        Command::Sessions => typed(ListTmuxSessions {})?,
        Command::Find { text, limit } => return find(client, &text, limit),
        Command::History { limit } => typed(ListHistory {
            limit,
            ..ListHistory::default()
        })?,
        Command::Read {
            agent,
            lines,
            check_input,
        } => typed(ReadAgent {
            id: resolve_id(client, &agent, Scope::Live)?,
            lines,
            check_input,
        })?,
        Command::Messages { agent, cursor } => {
            let (id, conversation) = resolve_entry(client, &agent, Scope::Conversation)?;
            replies = Some(conversation);
            typed(ReadAgentMessages {
                id: handle(id)?,
                cursor,
                since_start: false,
                load_images: false,
            })?
        }
        Command::Transcript {
            agent,
            limit,
            responses,
            reasoning,
        } => {
            let (id, conversation) = resolve_entry(client, &agent, Scope::Conversation)?;
            replies = Some(conversation);
            typed(ReadAgentHistory {
                before_ms: None,
                id: handle(id)?,
                limit,
                responses,
                reasoning,
                hidden: false,
            })?
        }
        Command::Progress {
            agent,
            cursor,
            from_turn_start,
            tool_calls,
            no_commentary,
            no_reasoning,
        } => (
            "read_agent_progress",
            object([
                ("id", resolve(client, &agent, Scope::Live)?),
                ("cursor", json!(cursor)),
                ("from_turn_start", json!(from_turn_start)),
                (
                    "content",
                    json!({"commentary": !no_commentary, "reasoning": !no_reasoning,
                        "tool_calls": tool_calls}),
                ),
            ]),
        ),
        Command::Todos { agent } => typed(ReadAgentTodos {
            id: resolve_id(client, &agent, Scope::Live)?,
        })?,
        Command::Plan { action } => match action {
            PlanAction::Set { items, phase } => {
                let todos = plan(&items, &phase)?;
                todos.validate()?;
                typed(SetAgentPlan { todos: Some(todos) })?
            }
            PlanAction::Clear => typed(SetAgentPlan { todos: None })?,
            PlanAction::Show => typed(AgentPlan {})?,
        },
        Command::Question { agent } => typed(ReadAgentQuestion {
            id: resolve_id(client, &agent, Scope::Live)?,
        })?,
        Command::Answer {
            agent,
            question_id,
            answers,
            cancel,
        } => {
            let answers = match answers {
                Some(answers) => json_argument(Some(&answers), "[]")?,
                None => json!([]),
            };
            ensure!(answers.is_array(), "ANSWERS must be a JSON array");
            (
                "answer_agent_question",
                json!({"id": resolve(client, &agent, Scope::Live)?,
                    "question_id": question_id, "answers": answers, "cancel": cancel}),
            )
        }
        Command::Send {
            agent,
            text,
            require_idle,
        } => {
            let text = match text.as_deref() {
                None | Some("-") => stdin()?,
                Some(text) => text.to_owned(),
            };
            let target = live_or_exited(client, &agent)?;
            let (Target::Live(listed) | Target::Exited(listed)) = &target;
            if !require_idle && listed["saves_messages"] == true {
                let mut sent = send_saved(client, worker, listed, &text)?;
                without_handles(&mut sent);
                explain_waiting(&mut sent);
                return Ok(sent);
            }
            let id = match target {
                Target::Live(agent) => agent["id"].clone(),
                Target::Exited(entry) => resume_for_input(client, &entry, RESUME_READY)?,
            };
            (
                "send_message",
                json!({"id": id, "text": text, "require_idle": require_idle}),
            )
        }
        Command::Image { agent, files, text } => {
            let images = files
                .iter()
                .map(|path| {
                    let bytes = std::fs::read(path)
                        .with_context(|| format!("Cannot read {}", path.display()))?;
                    let image = vendetta_media::Image::from_bytes(bytes)
                        .with_context(|| format!("{} is not a supported image", path.display()))?;
                    Ok(json!({"mime_type": image.mime(), "data": STANDARD.encode(image.bytes())}))
                })
                .collect::<Result<Vec<_>>>()?;
            (
                "send_image",
                json!({"id": resolve(client, &agent, Scope::Live)?, "text": text,
                    "images": images}),
            )
        }
        Command::Interrupt { agent } => typed(InterruptAgent {
            id: resolve_id(client, &agent, Scope::Live)?,
            ..InterruptAgent::default()
        })?,
        Command::Wait {
            agent,
            state,
            timeout,
        } => {
            // One just started counts what its start took.
            let asked = std::time::Instant::now();
            // No longer than the worker itself waits.
            let within = Duration::from_secs(timeout.unwrap_or(10).min(30));
            let id = live_within(client, &agent, within)?;
            let left = timeout.map(|seconds| seconds.saturating_sub(asked.elapsed().as_secs()));
            (
                "wait_for_agent",
                object([
                    ("id", id),
                    ("state", json!(state)),
                    ("timeout_seconds", json!(left)),
                ]),
            )
        }
        Command::Create(args) if args.person.is_some() => {
            let CreateArgs {
                provider,
                project,
                name,
                model,
                effort,
                person: Some(person),
                ..
            } = *args
            else {
                unreachable!()
            };
            (
                "create_agent",
                object([
                    ("person", json!(person)),
                    ("project", json!(project)),
                    ("provider", json!(provider)),
                    ("name", json!(name)),
                    ("model", json!(model)),
                    ("effort", json!(effort)),
                ]),
            )
        }
        Command::Create(args) => {
            let CreateArgs {
                cwd,
                provider,
                project,
                placement,
                headless,
                regular,
                place,
                terminal,
                name,
                model,
                effort,
                login,
                profile,
                manager,
                in_team,
                members,
                task,
                team_model,
                team_effort,
                person: None,
                prompt,
                prompt_file,
                ephemeral,
                role,
            } = *args
            else {
                unreachable!()
            };
            let placement = if headless {
                Some("headless".to_owned())
            } else if regular {
                Some("tmux".to_owned())
            } else {
                placement
            };
            let in_team = in_team
                .map(|manager| conversation(client, &manager))
                .transpose()?;
            let from_file = prompt_file
                .map(|path| {
                    std::fs::read_to_string(&path)
                        .with_context(|| format!("Cannot read {}", path.display()))
                })
                .transpose()?;
            let (prompt, task) = match from_file {
                Some(text) if manager => (None, Some(text)),
                Some(text) => (Some(text), task),
                None => (prompt, task),
            };
            let prompt = match prompt.as_deref() {
                Some("-") => Some(stdin()?),
                prompt => prompt.map(str::to_owned),
            };
            let members = members
                .iter()
                .map(|member| conversation(client, member))
                .collect::<Result<Vec<_>>>()?;
            let task = match task.as_deref() {
                Some("-") => Some(stdin()?),
                task => task.map(str::to_owned),
            };
            // Neither a project nor a cwd: a chat, in a folder of its own.
            // A project here starts in its checkout the worker picks, the
            // main one over a worktree; one with no record, in this folder.
            // On another place, the project by its record: it knows its
            // checkout, and this folder is not there.
            let elsewhere = place.as_deref().is_some_and(|place| place != HOST);
            let project_id = match &project {
                Some(project) if elsewhere && cwd.is_none() => project_id(client, project)?,
                _ => None,
            };
            let project = project.filter(|_| project_id.is_none());
            let cwd = match (cwd, &project) {
                (Some(cwd), _) => Some(std::path::absolute(cwd)?),
                (None, Some(project)) => Some(
                    match elsewhere {
                        false => checkout_here(client, project)?,
                        true => None,
                    }
                    .map_or_else(std::env::current_dir, Ok)?,
                ),
                (None, None) => None,
            };
            let profile = profile
                .as_deref()
                .map(|profile| json_argument(Some(profile), "{}"))
                .transpose()?;
            (
                "create_agent",
                object([
                    ("cwd", json!(cwd)),
                    ("provider", json!(provider)),
                    ("project", json!(project)),
                    ("project_id", json!(project_id)),
                    ("placement", json!(placement)),
                    ("place", json!(place)),
                    ("terminal", json!(terminal)),
                    ("name", json!(name)),
                    ("model", json!(model)),
                    ("effort", json!(effort)),
                    ("login", json!(login)),
                    ("session_profile", json!(profile)),
                    ("manager", json!(manager.then_some(true))),
                    ("managed_by", json!(in_team)),
                    ("members", json!((!members.is_empty()).then_some(members))),
                    ("task", json!(task)),
                    ("prompt", json!(prompt)),
                    ("ephemeral", json!(ephemeral.then_some(true))),
                    ("role", json!(role)),
                    ("caller", json!(super::named_agent())),
                    (
                        "team",
                        json!(
                            (team_model.is_some() || team_effort.is_some())
                                .then(|| -> Result<Value> {
                                    let provider = match provider.clone() {
                                        Some(provider) => provider,
                                        None => default_provider(client)?,
                                    };
                                    Ok(json!({provider: {"model": team_model, "effort": team_effort}}))
                                })
                                .transpose()?
                        ),
                    ),
                ]),
            )
        }
        Command::TeamDefaults {
            manager,
            provider,
            model,
            effort,
        } => {
            let manager = manager
                .map(|manager| conversation(client, &manager))
                .transpose()?;
            let team = client.request(&Team {
                manager: manager.clone(),
            })?;
            let provider = match provider {
                Some(provider) => provider,
                None => default_provider(client)?,
            };
            let current = team.choices.get(&provider).cloned().unwrap_or_default();
            if model.is_none() && effort.is_none() {
                return Ok(json!({
                    "manager": team.manager["conversation_key"],
                    "provider": provider,
                    "model": current.model,
                    "effort": current.effort,
                }));
            }
            // A part not named stays as it is; "default" clears it.
            let part = |given: Option<String>, kept: Option<String>| match given.as_deref() {
                Some("default") => None,
                Some(_) => given,
                None => kept,
            };
            typed(SetTeamChoice {
                manager,
                provider: Some(provider),
                model: part(model, current.model.clone()),
                effort: part(effort, current.effort.clone()),
            })?
        }
        Command::Team { manager } => typed(Team {
            manager: manager
                .map(|manager| conversation(client, &manager))
                .transpose()?,
        })?,
        Command::Adopt { agents } => typed(AssignAgents {
            manager: None,
            members: conversations(client, &agents)?,
        })?,
        Command::Assign { manager, agents } => typed(AssignAgents {
            manager: Some(conversation(client, &manager)?),
            members: conversations(client, &agents)?,
        })?,
        Command::Release { agents, manager } => typed(ReleaseAgents {
            agents: conversations(client, &agents)?,
            manager: manager
                .map(|manager| conversation(client, &manager))
                .transpose()?,
        })?,
        Command::Managers { agent, managers } => typed(SetManagers {
            agent: conversation(client, &agent)?,
            managers: conversations(client, &managers)?,
        })?,
        Command::Notify => ("notify_reply", json!({})),
        Command::TeamUpdates { agent, setting } => {
            let on = |word: &str| match word {
                "on" => Ok(true),
                "off" => Ok(false),
                other => bail!("Say on or off, not {other}"),
            };
            let (agent, setting) = match (agent, setting) {
                (Some(word), None) if matches!(word.as_str(), "on" | "off") => (None, Some(word)),
                other => other,
            };
            let manager = agent
                .map(|agent| conversation(client, &agent))
                .transpose()?;
            match setting {
                Some(word) => typed(SetTeamUpdates {
                    agent: manager,
                    on: on(&word)?,
                })?,
                None => {
                    let view = client.request(&Teams {})?;
                    let value = match &manager {
                        None => view.team_updates,
                        Some(manager) => view
                            .teams
                            .iter()
                            .find(|team| &team.manager == manager)
                            .map(|team| team.team_updates)
                            .context("That agent manages no team")?,
                    };
                    return Ok(json!({"agent": manager, "on": value}));
                }
            }
        }
        // Any key a reminder named: one no listing has, as another worker's
        // form of a member's key, goes to the worker as it is.
        Command::Ack { agents } => typed(vendetta_protocol::rpc::teams::AcknowledgeMembers {
            agents: agents
                .iter()
                .map(|reference| {
                    conversation(client, reference).or_else(|error| {
                        if reference.starts_with("vendetta:") {
                            Ok(reference.clone())
                        } else {
                            Err(error)
                        }
                    })
                })
                .collect::<Result<_>>()?,
        })?,
        Command::Mute { agents } => typed(MuteAgents {
            agents: conversations(client, &agents)?,
            muted: true,
        })?,
        Command::Unmute { agents } => typed(MuteAgents {
            agents: conversations(client, &agents)?,
            muted: false,
        })?,
        Command::Keep { agents } => typed(KeepAgents {
            agents: listed_keys(&agents)?,
            kept: true,
        })?,
        Command::Unkeep { agents } => typed(KeepAgents {
            agents: listed_keys(&agents)?,
            kept: false,
        })?,
        Command::Ephemeral { agents, off } => typed(EphemeralAgents {
            agents: listed_keys(&agents)?,
            ephemeral: !off,
        })?,
        Command::AutoDelete { dry_run: _ } => typed(AutoDeletePlan {})?,
        Command::Delete { agent } => {
            let agent = listed_key(&agent)?;
            typed(DeleteAgent {
                agent: match conversation(client, agent) {
                    Ok(conversation) => conversation,
                    // One no listing knows may still have chats: the worker looks.
                    Err(_) if vendetta_protocol::conversation_identity(agent).is_some() => {
                        agent.to_owned()
                    }
                    Err(error) => return Err(error),
                },
                caller: super::named_agent(),
                ..DeleteAgent::default()
            })?
        }
        Command::Move {
            agent,
            computer,
            now,
            knowing,
            project,
        } => {
            if computer.is_some() {
                eprintln!("Work that was not pushed and what runs in the background stay behind.");
            }
            let reply = client.call(
                MoveAgent::METHOD,
                MoveAgent {
                    agent: listed_key(&agent)?.to_owned(),
                    to: computer,
                    knowing: knowing
                        .map(|word| serde_json::from_value(serde_json::Value::String(word)))
                        .transpose()
                        .context("--knowing is copy_lacks or copy_unclear")?,
                    project,
                    only_moving: false,
                    stop: now.then_some(MoveStop::Now),
                }
                .params()?,
            )?;
            if reply["state"] == "waiting"
                && let Some(computer) = reply["computer"].as_str()
            {
                match reply["waiting"].as_str() {
                    Some("turn") => eprintln!("Moves to {computer} when this turn ends."),
                    Some("background") => {
                        eprintln!("Moves to {computer} when background work ends.")
                    }
                    _ => {}
                }
            }
            return Ok(reply);
        }
        Command::Options => typed(LaunchOptions {})?,
        Command::Resume { conversation, cwd } => typed(ResumeAgent {
            id: resolve_id(client, &conversation, Scope::Exited)?,
            cwd: match cwd {
                Some(cwd) => {
                    let cwd = std::path::absolute(cwd)?;
                    Some(
                        cwd.to_str()
                            .context("The folder's name isn't text")?
                            .to_owned(),
                    )
                }
                None => None,
            },
        })?,
        Command::Rename { agent, name } => typed(RenameAgent {
            id: Some(resolve_id(client, &agent, Scope::Conversation)?),
            conversation_key: None,
            name,
        })?,
        Command::Close { agent, guard_state } => typed(CloseAgent {
            id: resolve_id(client, &agent, Scope::Live)?,
            guard_state,
        })?,
        Command::Restart {
            agent,
            force,
            headless,
            regular,
            login,
        } => typed(RestartAgent {
            id: resolve_id(client, &agent, Scope::Live)?,
            force,
            headless: (headless || regular).then_some(headless),
            login: login.map(serde_json::from_value).transpose()?,
        })?,
        Command::Info { agent } => typed(AgentInfo(Conversation {
            id: Some(resolve_id(client, &agent, Scope::Conversation)?),
            conversation_key: None,
        }))?,
        Command::Commands { agent } => typed(AgentCommands(Conversation {
            id: Some(resolve_id(client, &agent, Scope::Conversation)?),
            conversation_key: None,
        }))?,
        Command::BindProfile {
            agent,
            profile,
            launch_token,
            server_key,
        } => (
            "bind_session_profile",
            json!({"id": resolve(client, &agent, Scope::Live)?,
                "session_profile": json_argument(Some(&profile), "{}")?,
                "expected_launch_token": launch_token, "expected_server_key": server_key}),
        ),
    };
    // A command that changes state is asked once more under its request ID
    // when the connection is lost: the worker runs it at most once.
    let ask = |method: &str, arguments: Value| {
        if vendetta_protocol_rt::RETRIED.contains(&method) {
            client.call_once(method, arguments)
        } else {
            client.call(method, arguments)
        }
    };
    // A launch on a place not made yet, a clone or a run, has it made first.
    let mut value = if method == "create_agent" {
        vendetta_protocol::rpc::projects::create_after_job(ask, arguments, CLONE_POLL, |_| {})?
    } else {
        ask(method, arguments)?
    };
    without_handles(&mut value);
    with_links(&mut value, replies.as_deref());
    if method == LaunchOptions::METHOD {
        with_denials(&mut value);
    }
    Ok(value)
}
