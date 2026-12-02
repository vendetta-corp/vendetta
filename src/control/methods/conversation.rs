//! Talking to an agent: its messages, progress, questions, approvals, prompts, and interrupts.

use super::*;
use vendetta_protocol::rpc::control::{
    AgentPlace, Caller, CallerIdentity, Flagged, NotifyReply, WorkTree,
};
use vendetta_protocol::rpc::conversation::{
    AnswerAgentApproval, AnswerAgentDialog, AnswerAgentQuestion, CancelPrompt, ReadAgentHistory,
    ReadAgentMessages, ReadAgentProgress, ReadFinal, RecordPrompt, SendMessage, SetAgentChoice,
    SetAgentPlan,
};

pub(super) const METHODS: &[Method] = &[
    ("read_final", read_final),
    ("read_agent_history", read_agent_history),
    ("prepare_agent_messages", prepare_agent_messages),
    ("read_agent_messages", read_agent_messages),
    ("read_agent_file_image", read_agent_file),
    ("read_agent_page", read_agent_file),
    ("read_agent_progress", read_agent_progress),
    ("read_agent_todos", read_agent_todos),
    ("set_agent_plan", set_agent_plan),
    ("agent_plan", agent_plan),
    ("read_agent_question", read_agent_question),
    ("read_agent_approval", read_agent_approval),
    ("read_agent_dialog", read_agent_dialog),
    ("answer_agent_dialog", answer_agent_dialog),
    ("answer_agent_approval", answer_agent_approval),
    ("answer_agent_question", answer_agent_question),
    ("send_message", send_message),
    ("set_agent_choice", set_agent_choice),
    ("interrupt_agent", interrupt_agent),
    ("record_prompt", record_prompt),
    ("cancel_prompt", cancel_prompt),
    ("notify_reply", notify_reply),
    ("caller_identity", caller_identity),
    ("agent_place", agent_place),
];

/// What chats and the apps read beside the agent calls.
fn read_final(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadFinal = serde_json::from_value(arguments)?;
    Ok(json!({"text":transcripts::read_final(&args.reference)?}))
}

fn read_agent_history(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgentHistory = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let entries = transcripts::history_of(
        &provider,
        &session_id,
        hint.as_deref(),
        args.limit.unwrap_or(transcripts::MAX_HISTORY_ENTRIES),
        transcripts::HistoryContent {
            responses: args.responses,
            reasoning: args.reasoning,
        },
    )?;
    control.read_by_manager(
        &conversation,
        entries
            .iter()
            .flatten()
            .filter_map(|entry| entry.anchor.clone()),
    );
    Ok(json!({"supported":entries.is_some(),"messages":entries.unwrap_or_default()}))
}

fn prepare_agent_messages(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    control.prompt_preflight(&args.id, true, false)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let cursor =
        transcripts::prepare_input(&provider, &session_id, &conversation, hint.as_deref())?;
    control.resolve(&args.id)?;
    Ok(json!({"id": args.id, "cursor": cursor}))
}

fn read_agent_messages(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgentMessages = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    // From its process's start, by this worker's clock, as the agent's own
    // transcript is timed: a chat opened for its launch misses no first reply.
    let since_ms = args
        .since_start
        .then(|| control.agents.get(&args.id))
        .flatten()
        .and_then(|identity| vendetta_protocol::process::started_ms(&identity.start));
    let result = transcripts::read(
        &provider,
        &session_id,
        &conversation,
        hint.as_deref(),
        args.cursor.as_deref(),
        since_ms,
    )?;
    if let Some(path) = &result.path {
        control
            .transcript_paths
            .insert(args.id.clone(), path.clone());
    }
    control.read_by_manager(
        &conversation,
        result
            .messages
            .iter()
            .map(|message| vendetta_protocol::reference::reply_anchor(&message.text)),
    );
    let messages: Vec<_> = result
        .messages
        .iter()
        .map(|message| {
            let mut value =
                json!({"id":message.id,"text":message.text,"schedule_run":message.schedule_run});
            if !message.images.is_empty() {
                value["images"] = json!(message.images);
            }
            if !message.image_refs.is_empty() {
                value["image_refs"] = json!(message.image_refs);
            }
            if let Some(reference) = &message.final_reference {
                value["final_reference"] = json!(reference);
            }
            value
        })
        .collect();
    let local_root = result.local_root.clone();
    let mut messages = messages;
    if crate::people::machines::inside::inside() {
        // In a machine, its own images go out as bytes: the host
        // never opens a path of the machine's.
        let cwd = control
            .resolve_recent(&args.id)
            .map(|(_, agent)| agent.cwd)
            .unwrap_or_default();
        for (value, message) in messages.iter_mut().zip(&result.messages) {
            if message.image_refs.is_empty() {
                continue;
            }
            if let Some(map) = value.as_object_mut() {
                map.remove("image_refs");
            }
            match crate::people::machines::inside::load_references(
                &message.image_refs,
                &message.images,
                &cwd,
                local_root.as_deref(),
            ) {
                Ok(loaded) => {
                    let mut images = message.images.clone();
                    images.extend(loaded);
                    value["images"] = json!(images);
                }
                Err(error) => value["images_error"] = json!(format!("{error:#}")),
            }
        }
    }
    Ok(json!({
        "id": args.id,
        "cursor": result.cursor,
        "messages": messages,
        "supported": result.supported,
        "has_more": result.has_more,
        "reset": result.reset,
        "untrusted": true,
        "local_root": local_root,
    }))
}

fn read_agent_file(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        crate::people::machines::inside::inside(),
        "{name} is for a machine agent"
    );
    let id = arguments["id"]
        .as_str()
        .context("Name the agent by its id")?
        .to_owned();
    control.resolve_recent(&id)?;
    control.still(&id)?;
    if name == "read_agent_file_image" {
        let path = arguments["path"]
            .as_str()
            .context("Name the image's path")?;
        let image = crate::people::machines::inside::file_image(path)?;
        Ok(json!({"id": id, "image": image}))
    } else {
        let page = arguments["page"].as_str().context("Name the page")?;
        Ok(json!({"id": id, "page": page, "data": crate::people::machines::inside::page(page)?}))
    }
}

fn read_agent_progress(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgentProgress = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let result = transcripts::read_progress(
        &provider,
        &session_id,
        &conversation,
        hint.as_deref(),
        args.cursor.as_deref(),
        args.from_turn_start,
        args.content,
    )?;
    if let Some(path) = result.path {
        control.transcript_paths.insert(args.id.clone(), path);
    }
    let mut tools = result.tools;
    // Codex's sub-agents are in its own records, which its harness reads.
    let mut subagents = result.subagents;
    // A native bridge's live sub-agents run apart from its transcript: Claude's
    // Mod tells them and their calls, omp's extension its task jobs. Progress
    // never waits on them.
    let capabilities = crate::agents::harness::capabilities(&provider);
    if (capabilities.has_mod || capabilities.native_reports)
        && let Ok((_, agent)) = control.resolve(&args.id)
        && let Some(identity) = control.agents.get(&args.id)
    {
        let (calls, listed) =
            crate::agents::interactive::read_tools(&agent, &identity.start).unwrap_or_default();
        if capabilities.has_mod {
            tools = transcripts::with_subagent_tools(tools, calls);
        }
        subagents.extend(listed);
    }
    subagents.truncate(vendetta_harness::native::MAX_SUBAGENTS);
    Ok(json!({
        "id": args.id,
        "supported": result.supported,
        "cursor": result.cursor,
        "text": result.text,
        "tools": tools,
        "subagents": subagents,
        "turn_id": result.turn_id,
        "schedule_run": result.schedule_run,
        "reset": result.reset,
    }))
}

/// The agent's todos: the plan it set itself, unless its harness reported a
/// newer list, else the harness's.
fn read_agent_todos(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let identity = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .clone();
    let harness = crate::agents::interactive::read_todos(&agent, &identity.start);
    control.still(&args.id)?;
    let (conversation, process) = plan_keys(&identity);
    let (supported, todos) = crate::agents::plans::shown(&conversation, &process, harness)?;
    Ok(json!({"id":args.id,"supported":supported,"todos":todos}))
}

/// A plan's conversation and the process that holds it.
fn plan_keys(identity: &Identity) -> (String, String) {
    let provider = &identity.provider;
    (
        conversation_key(
            &identity.boot,
            provider,
            identity.pid,
            &identity.start,
            &identity.session_id,
        ),
        process_key(&identity.boot, provider, identity.pid, &identity.start),
    )
}

/// The calling agent's listing handle; refused for any other caller.
fn calling_handle(control: &mut Control) -> Result<(String, String)> {
    let entry = control
        .calling_agent()
        .context("Only an agent has a plan of its own; the caller is not one")?;
    let id = entry["id"].as_str().context("Agent handle unavailable")?;
    let conversation = entry["conversation_key"]
        .as_str()
        .context("Agent conversation unavailable")?;
    Ok((id.to_owned(), conversation.to_owned()))
}

/// Sets the calling agent's own plan, kept in memory while its process runs
/// that conversation, and shown as its todos until its harness reports a
/// newer list.
fn set_agent_plan(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SetAgentPlan = serde_json::from_value(arguments)?;
    if let Some(todos) = &args.todos {
        todos.validate()?;
    }
    let (id, conversation) = calling_handle(control)?;
    let (_, agent) = control.resolve_recent(&id)?;
    let identity = control
        .agents
        .get(&id)
        .context("Agent identity unavailable")?
        .clone();
    let harness = crate::agents::interactive::read_todos(&agent, &identity.start)
        .ok()
        .map(|(_, todos)| todos);
    let (_, process) = plan_keys(&identity);
    let todos = args.todos.filter(|todos| !todos.is_empty());
    crate::agents::plans::set(&conversation, &process, todos.clone(), harness, |key| {
        vendetta_protocol::process_identity(key)
            .is_some_and(|(_, _, pid, start)| discovery::process_start(pid) == start)
    });
    Ok(json!({"conversation_key":conversation,"todos":todos}))
}

/// The calling agent's todos as clients show them.
fn agent_plan(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    empty(&arguments)?;
    let (id, conversation) = calling_handle(control)?;
    let shown = read_agent_todos(control, name, json!({"id": id}))?;
    Ok(
        json!({"conversation_key":conversation,"supported":shown["supported"],
        "todos":shown["todos"]}),
    )
}

fn read_agent_question(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    let inspection = crate::agents::interactive::inspect(&agent, start)?;
    control.still(&args.id)?;
    Ok(json!({
        "id":args.id,
        "question_pending":agent.question_pending,
        "question":inspection.as_ref().and_then(|inspection| inspection.question.as_ref()),
        "images_supported":inspection.as_ref().is_some_and(|inspection| inspection.images_supported),
    }))
}

/// The main loop's permission dialog a Mod-bridged agent has open, which
/// the owner can answer from the app.
fn read_agent_approval(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve(&args.id)?;
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    let approval = if agent.state == State::Approval {
        crate::agents::interactive::read_approval(&agent, &start)?
    } else {
        None
    };
    Ok(json!({"id": args.id, "approval": approval}))
}

/// A dialog a Mod-bridged agent waits on in its terminal that its bridge did
/// not raise (Claude's own confirmations, an MCP server's request), for the
/// owner to read: `{id, dialog}`, `dialog` null when none is open. Its
/// `answer` says how the owner can answer it from an app, absent where only
/// the terminal can: an agent in no tmux pane, or a dialog typed into once.
fn read_agent_dialog(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (pane, agent) = control.resolve(&args.id)?;
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    let dialog = if agent.state == State::Input && !agent.question_pending {
        crate::agents::interactive::read_dialog(&agent, &start)?
            .map(|dialog| crate::agents::dialogs::shown(dialog, pane.as_ref()))
    } else {
        None
    };
    Ok(json!({"id": args.id, "dialog": dialog}))
}

/// The owner's answer to that dialog, from an app device through the
/// supervised plugin serving it or the chooser: never an agent's, the
/// Master's, or a schedule's. `answered` once its Mod saw it closed;
/// `rejected`, with a `reason`, when nothing was typed; neither when it was
/// typed and the dialog stayed open (`not_closed`), the terminal's from then.
fn answer_agent_dialog(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: AnswerAgentDialog = serde_json::from_value(arguments)?;
    let refused = |reason: &str| {
        Ok(json!({"id": args.id, "answered": false, "rejected": true, "reason": reason}))
    };
    let choice = match (args.option, args.text.clone()) {
        (Some(index), None) => vendetta_harness::native::DialogChoice::Option(index),
        (None, Some(text)) => vendetta_harness::native::DialogChoice::Text(text),
        _ => return refused("invalid_answer"),
    };
    let Ok((pane, agent)) = control.controllable(&args.id) else {
        return refused("unavailable");
    };
    if agent.state != State::Input || agent.question_pending {
        return refused("closed");
    }
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    use crate::agents::dialogs::{Outcome, answer};
    match answer(
        &agent,
        &start,
        pane.as_ref(),
        &*control.host,
        &args.dialog_id,
        &choice,
    )? {
        Outcome::Answered => Ok(json!({"id": args.id, "answered": true})),
        Outcome::Refused(reason) => refused(reason),
        Outcome::NotClosed => Ok(json!({"id": args.id, "answered": false, "reason": "not_closed"})),
    }
}

/// The owner's answer to that dialog, from the chooser or an app device
/// through the supervised plugin serving it: never an agent's, the Master's,
/// or a schedule's.
fn answer_agent_approval(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: AnswerAgentApproval = serde_json::from_value(arguments)?;
    let refused = |reason: &str| json!({"id": args.id, "answered": false, "rejected": true, "reason": reason});
    let Ok((_, agent)) = control.resolve(&args.id) else {
        return Ok(refused("exited"));
    };
    if agent.state != State::Approval {
        return Ok(refused("closed"));
    }
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    match crate::agents::interactive::approve(&agent, &start, &args.approval_id, args.allow) {
        Ok(()) => Ok(json!({"id": args.id, "answered": true, "allow": args.allow})),
        Err(error) if crate::agents::interactive::rejected(&error) => Ok(refused(
            crate::agents::interactive::refusal_of(&error).map_or("unreachable", |why| why.code()),
        )),
        Err(error) => Err(error),
    }
}

fn answer_agent_question(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: AnswerAgentQuestion = serde_json::from_value(arguments)?;
    let refused =
        |reason: &str| Ok(json!({"id":args.id,"submitted":false,"rejected":true,"reason":reason}));
    let (_, agent) = match control.writable(&args.id, false) {
        Ok(target) => target,
        Err(_) if control.resolve(&args.id).is_err() => return refused("exited"),
        Err(_) => return refused("closed"),
    };
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    match crate::agents::interactive::answer(
        &agent,
        start,
        &args.question_id,
        &args.answers,
        args.cancel,
    ) {
        Ok(()) => Ok(json!({"id":args.id,"submitted":true})),
        Err(error) if crate::agents::interactive::rejected(&error) => refused(
            crate::agents::interactive::refusal_of(&error).map_or("unreachable", |why| why.code()),
        ),
        Err(error) => Err(error),
    }
}

fn send_message(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SendMessage = serde_json::from_value(arguments)?;
    if let Some(origin) = &args.origin
        && !control.machine_link
        && !control.coordinator_link
    {
        claimed_origin(origin)?;
    }
    // An agent quitting a declared agent would only have it resumed,
    // and five quits read as a crash loop: only the owner stops one.
    // From every source but the owner's own clients, schedules included.
    if quit_command(&args.text)
        && !control.is_owner()
        && let Ok((conversation, process)) = control.identity_keys(&args.id)
        && crate::projects::file::is_declared(&conversation, &process)
    {
        return Ok(json!({"id":args.id,"submitted":false,"rejected":true,
                "reason":"declared: its project's vendetta.toml keeps it running; only the owner stops it"}));
    }
    let valid_text = vendetta_protocol::text_ok(&args.text, 64 * 1024);
    let ready = if valid_text {
        control.prompt_preflight(
            &args.id,
            !args.require_idle,
            args.text.trim_start().starts_with('/'),
        )
    } else {
        Err(InputBlockReason::Unavailable)
    };
    // All checks above are read-only. Unlike a failure after submit
    // starts, their rejection cannot leave uncertain terminal input.
    let target = match ready {
        Ok(target) => target,
        Err(reason) => {
            return Ok(json!({"id":args.id,"submitted":false,"rejected":true,"reason":reason}));
        }
    };
    let (_, agent) = control.resolve(&args.id)?;
    let slash = args.text.trim_start().starts_with('/');
    let named = (!slash)
        .then(|| control.naming_for(&args.id, &args.text))
        .flatten();
    // Slash commands run as typed and have no read to wait for, unless a Mod
    // holds one behind its turn (below). A transcript watch starts before the
    // prompt can reach it.
    let tracked = control.prompt_target(&args.id);
    let watch = tracked
        .as_ref()
        .filter(|_| control.prompts.is_some() && !slash)
        .and_then(|target| crate::agents::prompts::Watch::transcript(target, &args.text));
    // Only a prompt someone records needs its sender found.
    let tracked = match tracked {
        Some(target) if control.prompts.is_some() || args.origin.is_some() => {
            Some((target, control.prompt_origin(args.origin.clone())))
        }
        _ => None,
    };
    let Some(target) = target else {
        let start = &control
            .agents
            .get(&args.id)
            .context("Agent identity unavailable")?
            .start;
        return match crate::agents::interactive::send_text(
            &agent,
            start,
            &args.text,
            args.require_idle,
            named.as_ref().map(|named| &named.naming),
        ) {
            Ok(submitted) => {
                control.prompted(&args.id);
                control.named(named, &agent.provider);
                let mut receipt = json!({"id":args.id,"submitted":true,"completed":false});
                match submitted {
                    // A slash command the Mod holds behind its turn waits as a prompt does.
                    Some((command, delivery))
                        if !slash || delivery == crate::agents::prompts::Delivery::Waiting =>
                    {
                        control.track_prompt(
                            &mut receipt,
                            tracked,
                            &args.text,
                            delivery,
                            Some(crate::agents::prompts::Watch::Bridge { command }),
                        )
                    }
                    Some(_) => {}
                    None if slash => {}
                    None => control.track_prompt(
                        &mut receipt,
                        tracked,
                        &args.text,
                        crate::agents::prompts::Delivery::Waiting,
                        watch,
                    ),
                }
                Ok(receipt)
            }
            Err(error) if crate::agents::interactive::rejected(&error) => {
                // Escape in its terminal: the harness itself dropped the prompt.
                let stopped = crate::agents::interactive::inspect(&agent, start)
                    .ok()
                    .flatten()
                    .is_some_and(|inspection| inspection.stopped);
                let mut receipt = json!({"id":args.id,"submitted":false,"rejected":true});
                if stopped {
                    receipt["reason"] = json!(InputBlockReason::Stopped);
                }
                Ok(receipt)
            }
            // A slash command whose dialog waits in the terminal.
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::TerminalPrompt) => {
                let reason = InputBlockReason::TerminalPrompt;
                Ok(json!({"id":args.id,"submitted":false,"rejected":true,
                    "reason":reason,"message":reason.message()}))
            }
            Err(error) => Err(error),
        };
    };
    target.submit(&args.text)?;
    control.prompted(&args.id);
    control.named(named, &agent.provider);
    let mut receipt = json!({"id":args.id,"submitted":true,"completed":false});
    if !slash {
        control.track_prompt(
            &mut receipt,
            tracked,
            &args.text,
            crate::agents::prompts::Delivery::Waiting,
            watch,
        );
    }
    Ok(receipt)
}

/// Moves a running agent to another model, effort, or both through its
/// provider's own commands, behind the same guards as a prompt: never into an
/// open question or approval. A Mod queues them behind a running turn; a
/// harness without one takes them typed, only while idle. The saved launch a restore repeats
/// takes them once the agent did. The owner's and supervised plugins' alone.
fn set_agent_choice(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: SetAgentChoice = serde_json::from_value(arguments)?;
    let id = match (args.id, args.conversation_key) {
        (Some(id), None) => id,
        (None, Some(key)) => control
            .live_handle(&key)
            .context(InputBlockReason::NotRunning)?,
        _ => bail!("Give either id or conversation_key"),
    };
    let choice = crate::agents::harnesses::Choice {
        model: args.model,
        effort: args.effort,
    };
    let (_, agent) = control.resolve(&id)?;
    let commands = crate::agents::harnesses::live_commands(&agent.provider, &choice)?;
    let reject = |reason: InputBlockReason| {
        Ok(
            json!({"id":id,"changed":false,"rejected":true,"reason":reason,
            "message":reason.message()}),
        )
    };
    // Typed commands would reach a working agent's turn: only while idle.
    let queued = agent.state == State::Running;
    if queued && !crate::agents::harness::capabilities(agent.provider.as_str()).has_mod {
        return reject(InputBlockReason::Working);
    }
    for command in &commands {
        let target = match control.prompt_preflight(
            &id,
            crate::agents::harness::capabilities(agent.provider.as_str()).has_mod,
            true,
        ) {
            Ok(target) => target,
            Err(reason) => return reject(reason),
        };
        let (_, current) = control.resolve(&id)?;
        let start = control
            .agents
            .get(&id)
            .context("Agent identity unavailable")?
            .start
            .clone();
        match target {
            Some(target) => target.submit(command)?,
            None => {
                match crate::agents::interactive::send_text(&current, &start, command, false, None)
                {
                    Ok(_) => {}
                    Err(error) if crate::agents::interactive::rejected(&error) => {
                        let stopped = crate::agents::interactive::inspect(&current, &start)
                            .ok()
                            .flatten()
                            .is_some_and(|inspection| inspection.stopped);
                        return reject(if stopped {
                            InputBlockReason::Stopped
                        } else {
                            InputBlockReason::Unavailable
                        });
                    }
                    // Claude asks in its terminal to confirm the change, which
                    // waits for that answer.
                    Err(error)
                        if error.downcast_ref() == Some(&InputBlockReason::TerminalPrompt) =>
                    {
                        return reject(InputBlockReason::TerminalPrompt);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    control.prompted(&id);
    let identity = control
        .agents
        .get(&id)
        .context("Agent identity unavailable")?;
    // The change reached the agent: a launch that cannot be updated keeps
    // the agent's new model all the same, and says so.
    let saved = crate::agents::launch::rechoose(
        &identity.server,
        identity.pane_pid,
        &identity.pane_start,
        &identity.provider,
        &identity.session_id,
        &choice,
    );
    Ok(json!({"id":id,"changed":true,"queued":queued,
        "model":choice.model,"effort":choice.effort,
        "saved":saved.as_ref().is_ok_and(|saved| *saved),
        "save_error":saved.err().map(|error| format!("{error:#}"))}))
}

fn interrupt_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let reject = |reason: InputBlockReason| {
        Ok(json!({"id":args.id,"interrupt_sent":false,"rejected":true,"reason":reason}))
    };
    // Checks before sending are read-only; their rejection sends nothing.
    let (pane, agent) = match control.writable(&args.id, true) {
        Ok(target) => target,
        Err(error) => return reject(InputBlockReason::from_error(error)),
    };
    if agent.state != State::Running {
        return reject(InputBlockReason::NotRunning);
    }
    if agent.question_pending {
        return reject(InputBlockReason::QuestionPending);
    }
    // A native bridge ends the turn as Escape does, with or without
    // a terminal; others take Ctrl+C in their pinned pane.
    if crate::agents::harness::capabilities(agent.provider.as_str()).native_interaction {
        let start = &control
            .agents
            .get(&args.id)
            .context("Agent identity unavailable")?
            .start;
        match crate::agents::interactive::interrupt(&agent, start) {
            Ok(()) => {}
            Err(error) if crate::agents::interactive::rejected(&error) => {
                return reject(InputBlockReason::Unavailable);
            }
            Err(error) => {
                eprintln!(
                    "vendetta: native interrupt of {} failed: {error:#}",
                    args.id
                );
                return Err(error);
            }
        }
    } else {
        let Some(pane) = pane else {
            return reject(InputBlockReason::NoTerminal);
        };
        control
            .host
            .pin(&pane)?
            .key(crate::hosts::host::KeyPress::ctrl('c'))?;
    }
    Ok(json!({"id":args.id,"interrupt_sent":true}))
}

/// Who sent a prompt the scheduler submitted from its own process.
fn record_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: RecordPrompt = serde_json::from_value(arguments)?;
    claimed_origin(&args.origin)?;
    ensure!(
        args.text_hash.len() == 64
            && args
                .text_hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && !args.conversation_key.is_empty()
            && args.conversation_key.len() <= 512,
        "Invalid prompt record"
    );
    ensure!(
        control.launcher().is_none(),
        "An agent's prompts are its own"
    );
    if !control.scheduler_caller() {
        control.require_owner_or_worker(name)?;
    }
    let prompts = control
        .prompts
        .as_ref()
        .context("Prompts are not tracked here")?;
    let id = prompts.lock().unwrap().record(
        args.conversation_key,
        args.text_hash,
        args.origin,
        chrono::Utc::now().timestamp_millis(),
    );
    Ok(json!({ "prompt": id }))
}

/// Withdraws a waiting prompt where its harness still holds it: the owner's
/// alone. `{prompt, cancelled: true}` once withdrawn, else `cancelled: false`
/// with a `reason`; an outcome the bridge leaves unknown is an error, never
/// tried again.
fn cancel_prompt(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: CancelPrompt = serde_json::from_value(arguments)?;
    control.require_owner_or_worker(name)?;
    let prompts = control
        .prompts
        .clone()
        .context("Prompts are not tracked here")?;
    let refused =
        |reason: &str| json!({"prompt": args.prompt, "cancelled": false, "reason": reason});
    let withdrawable = prompts.lock().unwrap().withdrawable(&args.prompt);
    let (target, command) = match withdrawable {
        Ok(held) => held,
        Err(why) => return Ok(refused(why.reason())),
    };
    // Only the exact process it went to can still hold it.
    if crate::agents::discovery::process_start(target.pid) != target.start {
        return Ok(refused("gone"));
    }
    match crate::agents::prompts::withdraw(&target, &command) {
        Ok(()) => {
            prompts
                .lock()
                .unwrap()
                .cancel(&args.prompt, chrono::Utc::now().timestamp_millis());
            Ok(json!({"prompt": args.prompt, "cancelled": true}))
        }
        // No longer held: it went to the agent, or is going.
        Err(error) if crate::agents::interactive::rejected(&error) => Ok(refused("delivered")),
        Err(error) => {
            eprintln!(
                "vendetta: withdrawing prompt {} is uncertain: {error:#}",
                args.prompt
            );
            Err(error.context("Whether the prompt was withdrawn is unknown; it is not tried again"))
        }
    }
}

/// Where a listed agent works: its work tree's top and branch, read with
/// `rev-parse` in its working directory, which runs nothing of the repo's.
/// For a machine's agent the host asks the machine, which reads its own.
fn agent_place(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised("agent_place")?;
    let AgentPlace { id } = serde_json::from_value(arguments)?;
    let pid = control
        .agents
        .get(&id)
        .map(|identity| identity.pid)
        .context("Unknown agent handle; call list_agents first")?;
    let cwd =
        std::fs::read_link(format!("/proc/{pid}/cwd")).context("Its working directory is gone")?;
    let place = crate::people::machines::inside::with_place(json!({"cwd": cwd.to_string_lossy()}));
    let text = |key: &str| place[key].as_str().map(str::to_owned);
    Ok(serde_json::to_value(WorkTree {
        top: text("top"),
        branch: text("branch"),
    })?)
}

/// Who is calling, as a plugin command's plugin is told: the nearest agent
/// among the caller's ancestors, its working directory, and whether it is
/// the owner (a supervised plugin, the chooser, or no agent's process).
fn caller_identity(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: CallerIdentity = serde_json::from_value(arguments)?;
    let owner = control.is_owner();
    let agent = if owner { None } else { control.launcher() };
    let cwd = control
        .peer
        .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok())
        .map(|path| path.display().to_string());
    Ok(serde_json::to_value(Caller {
        owner: owner || agent.is_none(),
        conversation_key: agent,
        cwd,
    })?)
}

/// A manager's quiet turn, the calling agent's, needs the owner after all.
fn notify_reply(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: NotifyReply = serde_json::from_value(arguments)?;
    let caller = control
        .launcher()
        .context("Only an agent flags its own reply; the caller is not one")?;
    let flagged = if crate::agents::relay::flag(&caller) {
        Flagged {
            conversation_key: caller,
            flagged: true,
            ..Flagged::default()
        }
    } else {
        Flagged {
            conversation_key: caller,
            flagged: false,
            rejected: true,
            reason: Some(
                "No quiet turn of yours is running: replies to the owner's prompts reach them anyway"
                    .into(),
            ),
        }
    };
    Ok(serde_json::to_value(flagged)?)
}
