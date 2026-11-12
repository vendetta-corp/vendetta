//! Talking to an agent: its messages, progress, questions, approvals, prompts, and interrupts.

use super::*;

pub(super) const METHODS: &[Method] = &[
    ("read_final", read_final),
    ("read_agent_history", read_agent_history),
    ("prepare_agent_messages", prepare_agent_messages),
    ("read_agent_messages", read_agent_messages),
    ("read_agent_file_image", read_agent_file),
    ("read_agent_page", read_agent_file),
    ("read_agent_progress", read_agent_progress),
    ("read_agent_todos", read_agent_todos),
    ("read_agent_question", read_agent_question),
    ("read_agent_approval", read_agent_approval),
    ("answer_agent_approval", answer_agent_approval),
    ("answer_agent_question", answer_agent_question),
    ("send_message", send_message),
    ("interrupt_agent", interrupt_agent),
    ("record_prompt", record_prompt),
    ("notify_reply", notify_reply),
];

/// What messaging and the apps read beside the agent calls.
fn read_final(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadFinal = serde_json::from_value(arguments)?;
    Ok(json!({"text":mcp_messages::read_final(&args.reference)?}))
}

fn read_agent_history(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadHistory = serde_json::from_value(arguments)?;
    let (provider, session_id, _, hint) = control.message_target(&args.id)?;
    let entries = mcp_messages::history_of(
        &provider,
        &session_id,
        hint.as_deref(),
        args.limit,
        mcp_messages::HistoryContent {
            responses: args.responses,
            reasoning: args.reasoning,
        },
    )?;
    let (_, _, conversation, _) = control.message_target(&args.id)?;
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
        mcp_messages::prepare_input(&provider, &session_id, &conversation, hint.as_deref())?;
    control.resolve(&args.id)?;
    Ok(json!({"id": args.id, "cursor": cursor}))
}

fn read_agent_messages(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadMessages = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let result = mcp_messages::read(
        &provider,
        &session_id,
        &conversation,
        hint.as_deref(),
        args.cursor.as_deref(),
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
            .map(|message| muxscope_protocol::reference::reply_anchor(&message.text)),
    );
    let messages: Vec<_> = result
        .messages
        .iter()
        .map(|message| {
            let mut value =
                json!({"id":message.id,"text":message.text,"reminder_key":message.reminder_key});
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
    let local_root = Provider::parse(&provider)
        .zip(result.path.as_deref())
        .and_then(|(provider, path)| crate::providers::local_root(provider, path));
    let mut messages = messages;
    if crate::machines::inside::inside() {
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
            match crate::machines::inside::load_references(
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
        crate::machines::inside::inside(),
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
        let image = crate::machines::inside::file_image(path)?;
        Ok(json!({"id": id, "image": image}))
    } else {
        let page = arguments["page"].as_str().context("Name the page")?;
        Ok(json!({"id": id, "page": page, "data": crate::machines::inside::page(page)?}))
    }
}

fn read_agent_progress(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadProgress = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let result = mcp_messages::read_progress(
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
    // A Claude session's subagents run apart from its transcript; its
    // Mod tells their calls. Progress never waits on them.
    if Provider::parse(&provider) == Some(Provider::Claude)
        && let Ok((_, agent)) = control.resolve(&args.id)
        && let Some(identity) = control.agents.get(&args.id)
    {
        let subagents = crate::interactive::read_tools(&agent, &identity.start);
        tools = mcp_messages::with_subagent_tools(tools, subagents.unwrap_or_default());
    }
    Ok(json!({
        "id": args.id,
        "supported": result.supported,
        "cursor": result.cursor,
        "text": result.text,
        "tools": tools,
        "turn_id": result.turn_id,
        "reminder_key": result.reminder_key,
        "reset": result.reset,
    }))
}

fn read_agent_todos(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    let (supported, todos) = crate::interactive::read_todos(&agent, start)?;
    control.still(&args.id)?;
    Ok(json!({"id":args.id,"supported":supported,"todos":todos}))
}

fn read_agent_question(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Id = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    let inspection = crate::interactive::inspect(&agent, start)?;
    control.still(&args.id)?;
    Ok(json!({
        "id":args.id,
        "question_pending":agent.question_pending,
        "question":inspection.as_ref().and_then(|inspection| inspection.question.as_ref()),
        "images_supported":inspection.as_ref().is_some_and(|inspection| inspection.images_supported),
    }))
}

/// The main loop's permission dialog a Claude agent has open, which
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
        crate::interactive::read_approval(&agent, &start)?
    } else {
        None
    };
    Ok(json!({"id": args.id, "approval": approval}))
}

/// The owner's answer to that dialog, from an app the messaging
/// plugin serves: never an agent's, the Master's, or a schedule's.
fn answer_agent_approval(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_supervised(name)?;
    let args: AnswerApproval = serde_json::from_value(arguments)?;
    let refused = json!({"id": args.id, "answered": false, "rejected": true});
    let Ok((_, agent)) = control.resolve(&args.id) else {
        return Ok(refused);
    };
    if agent.state != State::Approval {
        return Ok(refused);
    }
    let start = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start
        .clone();
    match crate::interactive::approve(&agent, &start, &args.approval_id, args.allow) {
        Ok(()) => Ok(json!({"id": args.id, "answered": true, "allow": args.allow})),
        Err(error) if crate::interactive::rejected(&error) => Ok(refused),
        Err(error) => Err(error),
    }
}

fn answer_agent_question(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: AnswerQuestion = serde_json::from_value(arguments)?;
    let (_, agent) = match control.writable(&args.id, false) {
        Ok(target) => target,
        Err(_) => return Ok(json!({"id":args.id,"submitted":false,"rejected":true})),
    };
    let start = &control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .start;
    match crate::interactive::answer(&agent, start, &args.question_id, &args.answers, args.cancel) {
        Ok(()) => Ok(json!({"id":args.id,"submitted":true})),
        Err(error) if crate::interactive::rejected(&error) => {
            Ok(json!({"id":args.id,"submitted":false,"rejected":true}))
        }
        Err(error) => Err(error),
    }
}

fn send_message(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Send = serde_json::from_value(arguments)?;
    if let Some(origin) = &args.origin
        && !control.machine_link
    {
        claimed_origin(origin)?;
    }
    // An agent quitting a declared agent would only have it resumed,
    // and five quits read as a crash loop: only the owner stops one.
    // From every source but the owner's own clients, schedules included.
    if quit_command(&args.text)
        && !control.is_owner()
        && let Ok((conversation, process)) = control.identity_keys(&args.id)
        && crate::project_file::is_declared(&conversation, &process)
    {
        return Ok(json!({"id":args.id,"submitted":false,"rejected":true,
                "reason":"declared: its project's muxscope.toml keeps it running; only the owner stops it"}));
    }
    let valid_text = !args.text.trim().is_empty()
        && args.text.len() <= 64 * 1024
        && !args
            .text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t');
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
    let named = (!args.text.trim_start().starts_with('/'))
        .then(|| control.naming_for(&args.id, &args.text))
        .flatten();
    // Slash commands run as typed and have no read to wait for. A
    // transcript watch starts before the prompt can reach it.
    let tracked = (!args.text.trim_start().starts_with('/'))
        .then(|| control.prompt_target(&args.id))
        .flatten();
    let watch = tracked
        .as_ref()
        .filter(|_| control.prompts.is_some())
        .and_then(|target| crate::prompts::Watch::transcript(target, &args.text));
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
        return match crate::interactive::send_text(
            &agent,
            start,
            &args.text,
            args.require_idle,
            named.as_ref().map(|named| &named.naming),
        ) {
            Ok(claude) => {
                control.prompted(&args.id);
                control.named(named, agent.provider);
                let mut receipt = json!({"id":args.id,"submitted":true,"completed":false});
                match claude {
                    Some((command, delivery)) => control.track_prompt(
                        &mut receipt,
                        tracked,
                        &args.text,
                        delivery,
                        Some(crate::prompts::Watch::Claude { command }),
                    ),
                    None => control.track_prompt(
                        &mut receipt,
                        tracked,
                        &args.text,
                        crate::prompts::Delivery::Waiting,
                        watch,
                    ),
                }
                Ok(receipt)
            }
            Err(error) if crate::interactive::rejected(&error) => {
                // Escape in its terminal: Claude itself dropped the prompt.
                let stopped = crate::interactive::inspect(&agent, start)
                    .ok()
                    .flatten()
                    .is_some_and(|inspection| inspection.stopped);
                let mut receipt = json!({"id":args.id,"submitted":false,"rejected":true});
                if stopped {
                    receipt["reason"] = json!(InputBlockReason::Stopped);
                }
                Ok(receipt)
            }
            Err(error) => Err(error),
        };
    };
    target.submit(&args.text)?;
    control.prompted(&args.id);
    control.named(named, agent.provider);
    let mut receipt = json!({"id":args.id,"submitted":true,"completed":false});
    control.track_prompt(
        &mut receipt,
        tracked,
        &args.text,
        crate::prompts::Delivery::Waiting,
        watch,
    );
    Ok(receipt)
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
    if crate::providers::supports_native_interaction(agent.provider) {
        let start = &control
            .agents
            .get(&args.id)
            .context("Agent identity unavailable")?
            .start;
        match crate::interactive::interrupt(&agent, start) {
            Ok(()) => {}
            Err(error) if crate::interactive::rejected(&error) => {
                return reject(InputBlockReason::Unavailable);
            }
            Err(error) => return Err(error),
        }
    } else {
        let Some(pane) = pane else {
            return reject(InputBlockReason::NoTerminal);
        };
        control
            .host
            .pin(&pane)?
            .key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))?;
    }
    Ok(json!({"id":args.id,"interrupt_sent":true}))
}

/// Who sent a prompt the scheduler submitted from its own process.
fn record_prompt(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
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
        control.is_owner() || control.launcher().is_none(),
        "An agent's prompts are its own"
    );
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

/// A manager's quiet turn, the calling agent's, needs the owner after all.
fn notify_reply(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    empty(&arguments)?;
    let caller = control
        .launcher()
        .context("Only an agent flags its own reply; the caller is not one")?;
    Ok(if crate::relay::flag(&caller) {
        json!({"conversation_key": caller, "flagged": true})
    } else {
        json!({"conversation_key": caller, "flagged": false, "rejected": true,
                "reason": "No quiet turn of yours is running: replies to the owner's prompts reach them anyway"})
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMessages {
    id: String,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadProgress {
    id: String,
    cursor: Option<String>,
    #[serde(default)]
    from_turn_start: bool,
    #[serde(default)]
    content: mcp_messages::ProgressContent,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordPrompt {
    conversation_key: String,
    text_hash: String,
    origin: crate::prompts::Origin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerQuestion {
    id: String,
    question_id: String,
    #[serde(default)]
    answers: Vec<muxscope_protocol::Answer>,
    #[serde(default)]
    cancel: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerApproval {
    id: String,
    approval_id: String,
    allow: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadFinal {
    reference: muxscope_protocol::FinalReference,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadHistory {
    id: String,
    #[serde(default = "default_history_limit")]
    limit: usize,
    /// Also the agent's responses between steps, not only its final answers.
    #[serde(default)]
    responses: bool,
    /// Also the agent's readable thinking, each block an entry of its own.
    #[serde(default)]
    reasoning: bool,
}
