//! Talking to an agent: its messages, progress, questions, approvals, prompts, and interrupts.

mod files;
mod hearing;
pub(in crate::control) mod inbox;
pub(super) use hearing::unheard;
mod interaction;
pub(in crate::control::methods) mod prompts;
pub(in crate::control::methods) mod queue;

use super::*;
use vendetta_protocol::relayed::AgentJobs;
use vendetta_protocol::rpc::conversation::{
    AgentHistory, AgentLive, AgentMessage, AgentMessages, AgentPlan, AgentProgress, AgentTodos,
    AgentTool, FinalText, MAX_LIVE_WAIT_MS, Plan, PlanSet, PrepareAgentMessages, Prepared,
    ReadAgentHistory, ReadAgentJobs, ReadAgentLive, ReadAgentMessages, ReadAgentProgress,
    ReadAgentTodos, ReadAgentTool, ReadFinal, SetAgentPlan,
};

#[cfg(test)]
pub(in crate::control::methods) use prompts::{submit_guarded, submit_guarded_with, submit_seen};

pub(super) const METHODS: &[Method] = &[
    ("read_final", read_final),
    ("read_agent_history", read_agent_history),
    ("prepare_agent_messages", prepare_agent_messages),
    ("read_agent_messages", read_agent_messages),
    ("read_agent_file_image", files::read_agent_file),
    ("read_agent_file", files::read_agent_file_piece),
    ("read_agent_page", files::read_agent_file),
    ("read_page", files::read_page),
    ("page_state", files::page_state),
    ("save_page_state", files::save_page_state),
    ("read_agent_live", read_agent_live),
    ("read_agent_progress", read_agent_progress),
    ("read_agent_jobs", read_agent_jobs),
    ("read_agent_tool", read_agent_tool),
    ("read_agent_todos", read_agent_todos),
    ("set_agent_plan", set_agent_plan),
    ("agent_plan", agent_plan),
    ("read_agent_question", interaction::read_agent_question),
    ("read_agent_approval", interaction::read_agent_approval),
    ("read_agent_dialog", interaction::read_agent_dialog),
    ("answer_agent_dialog", interaction::answer_agent_dialog),
    ("answer_agent_approval", interaction::answer_agent_approval),
    ("answer_agent_question", interaction::answer_agent_question),
    ("send_message", prompts::send_message),
    ("set_agent_choice", prompts::set_agent_choice),
    ("interrupt_agent", prompts::interrupt_agent),
    ("record_prompt", prompts::record_prompt),
    ("cancel_prompt", prompts::cancel_prompt),
    ("edit_prompt", inbox::edit_prompt),
    ("hear_prompt", hearing::hear_prompt),
    ("queue_prompt", queue::queue_prompt),
    ("notify_reply", prompts::notify_reply),
    ("acknowledge_members", prompts::acknowledge_members),
    ("caller_identity", prompts::caller_identity),
    ("agent_place", prompts::agent_place),
];

/// What chats and the apps read beside the agent calls.
fn read_final(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadFinal = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(FinalText {
        text: transcripts::read_final(&args.reference)?,
    })?)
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
            hidden: args.hidden,
        },
        control.process_started_ms(&args.id),
        args.before_ms,
    )?;
    control.read_by_manager(
        &conversation,
        entries
            .iter()
            .flatten()
            .filter_map(|entry| entry.anchor.clone()),
    );
    Ok(serde_json::to_value(AgentHistory {
        supported: entries.is_some(),
        messages: entries
            .unwrap_or_default()
            .into_iter()
            .map(transcripts::HistoryEntry::shown)
            .collect(),
    })?)
}

fn prepare_agent_messages(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: PrepareAgentMessages = serde_json::from_value(arguments)?;
    control.prompt_preflight(&args.id, true, false)?;
    let (provider, session_id, conversation, hint) = control.message_target(&args.id)?;
    let cursor =
        transcripts::prepare_input(&provider, &session_id, &conversation, hint.as_deref())?;
    control.resolve(&args.id)?;
    Ok(serde_json::to_value(Prepared {
        id: args.id,
        cursor,
    })?)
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
        .and_then(|identity| vendetta_protocol_rt::process::started_ms(&identity.start));
    let result = transcripts::read(
        &provider,
        &session_id,
        &conversation,
        hint.as_deref(),
        args.cursor.as_deref(),
        since_ms,
        control.agent_ended(&args.id),
    )?;
    if let Some(path) = &result.path {
        control
            .transcript_paths
            .insert(args.id.clone(), path.clone());
    }
    if let Some(until_ms) = result.held_until_ms
        && let Ok((_, process)) = control.identity_keys(&args.id)
    {
        crate::control::server::held_until(&process, until_ms);
    }
    control.read_by_manager(
        &conversation,
        result
            .messages
            .iter()
            .map(|message| vendetta_protocol::reference::reply_anchor(&message.text)),
    );
    if !result.messages.is_empty() {
        vendetta_agents::agents::message_log::said(&provider, &session_id);
    }
    let records = result.messages.iter();
    let records: Vec<_> = records.map(|message| message.record.clone()).collect();
    let quiet =
        vendetta_agents::agents::message_log::turns::are_replies_quiet(&conversation, &records);
    let mut messages: Vec<AgentMessage> = result
        .messages
        .iter()
        .zip(quiet)
        .map(|(message, quiet)| AgentMessage {
            id: message.id.clone(),
            text: message.text.clone(),
            schedule_run: message.schedule_run.clone(),
            images: message.images.clone(),
            image_refs: message.image_refs.clone(),
            final_reference: message.final_reference.clone(),
            images_error: None,
            error: message.error,
            quiet,
            record: message.record.clone(),
        })
        .collect();
    let local_root = result.local_root.clone();
    if vendetta_base::settings::sandboxes::inside() || args.load_images {
        // In a sandbox, its own images go out as bytes: the host
        // never opens a path of the sandbox's. So do they for a reader away
        // from this disk (another worker, the coordinator's app).
        let cwd = control.folder_of(&args.id).unwrap_or_default();
        for (shown, message) in messages.iter_mut().zip(&result.messages) {
            if message.image_refs.is_empty() {
                continue;
            }
            shown.image_refs.clear();
            match vendetta_people::people::sandboxes::inside::load_references(
                &message.image_refs,
                &message.images,
                &cwd,
                local_root.as_deref(),
            ) {
                Ok(loaded) => shown.images.extend(loaded),
                Err(error) => shown.images_error = Some(format!("{error:#}")),
            }
        }
    }
    let unwritten = result.path.is_none()
        && vendetta_agents::agents::harness::capabilities(&provider).plugin_transcripts;
    Ok(serde_json::to_value(AgentMessages {
        id: args.id,
        unwritten,
        cursor: result.cursor,
        messages,
        supported: result.supported,
        has_more: result.has_more,
        reset: result.reset,
        untrusted: true,
        local_root,
        held_until_ms: result.held_until_ms,
    })?)
}

/// One tool call of a conversation in full: its input and, once written, its
/// result, read from the transcript. Output can hold anything the agent read,
/// so it is the owner's, as files are: a person across a share reaches it
/// through the sharer's worker, which checks the share. The conversation is
/// found as `agent_info` finds it, live or recorded; none known gives no detail.
fn read_agent_tool(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_linked_owner(name)?;
    let args: ReadAgentTool = serde_json::from_value(arguments)?;
    ensure!(
        !args.conversation_key.is_empty()
            && args.conversation_key.len() <= 512
            && !args.key.is_empty()
            && args.key.len() <= 32
            && args.key.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "Invalid conversation or tool key"
    );
    let detail = match control.conversation(&args.conversation_key) {
        Ok((provider, session_id, hint)) => transcripts::read_tool_detail(
            &provider,
            &session_id,
            &args.conversation_key,
            hint.as_deref(),
            &args.key,
        )?,
        Err(_) => None,
    };
    Ok(serde_json::to_value(AgentTool { detail })?)
}

/// What a live agent runs in the background, and one job of it in full. The caller names a job, never
/// a file: the harness finds the output of one its own records say it started. Its text is the
/// owner's, as a tool call's; it goes into this answer and nowhere else.
fn read_agent_jobs(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_linked_owner(name)?;
    let args: ReadAgentJobs = serde_json::from_value(arguments)?;
    ensure!(
        !args.conversation_key.is_empty() && args.conversation_key.len() <= 512,
        "Invalid conversation key"
    );
    ensure!(
        args.job.as_ref().is_none_or(|job| {
            !job.is_empty() && job.len() <= 128 && !job.chars().any(char::is_control)
        }),
        "Invalid job"
    );
    let (pid, background) = control.background(&args.conversation_key)?;
    if background.is_empty() && args.job.is_none() {
        return Ok(serde_json::to_value(AgentJobs::default())?);
    }
    // A job may be open while its agent goes.
    let Ok((provider, session_id, hint)) = control.conversation(&args.conversation_key) else {
        return Ok(serde_json::to_value(AgentJobs::default())?);
    };
    Ok(serde_json::to_value(transcripts::read_jobs(
        &provider,
        &session_id,
        &args.conversation_key,
        hint.as_deref(),
        &background,
        pid,
        args.job.as_deref(),
    )?)?)
}

/// The reply being written. Its text goes from the agent's helper into this answer and nowhere else.
fn read_agent_live(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgentLive = serde_json::from_value(arguments)?;
    let (_, agent) = control.resolve_recent(&args.id)?;
    let identity = (control.agents.get(&args.id)).context("Agent identity unavailable")?;
    let wait = args.wait_ms.unwrap_or_default().min(MAX_LIVE_WAIT_MS);
    let live = vendetta_agents::agents::interactive::read_live(
        &agent,
        &identity.start,
        args.after,
        Duration::from_millis(wait),
    )?;
    control.still(&args.id)?;
    Ok(serde_json::to_value(AgentLive {
        id: args.id,
        ..live
    })?)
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
    if result.supported && args.cursor.as_ref() != Some(&result.cursor) {
        vendetta_agents::agents::message_log::said(&provider, &session_id);
    }
    let mut tools = result.tools;
    // Codex's sub-agents are in its own records, which its harness reads.
    let mut subagents = result.subagents;
    // A native bridge's live sub-agents run apart from its transcript: Claude's
    // Mod tells them and their calls, omp's extension its task jobs. Progress
    // never waits on them, nor on a fresh scan: the exchange checks the
    // process itself.
    let capabilities = control.agents.get(&args.id).map_or_else(
        || vendetta_agents::agents::harness::capabilities(&provider),
        |identity| identity.can(),
    );
    if (capabilities.has_mod || capabilities.native_reports)
        && let Ok((_, agent)) = control.resolve_recent(&args.id)
        && let Some(identity) = control.agents.get(&args.id)
    {
        let (calls, listed) =
            vendetta_agents::agents::interactive::read_tools(&agent, &identity.start)
                .unwrap_or_default();
        if capabilities.has_mod {
            tools = transcripts::with_subagent_tools(tools, calls);
        }
        subagents.extend(listed);
    }
    subagents.truncate(vendetta_harness::native::MAX_SUBAGENTS);
    Ok(serde_json::to_value(AgentProgress {
        id: args.id,
        supported: result.supported,
        cursor: result.cursor,
        text: result.text,
        tools,
        subagents,
        edits: result.edits,
        pieces: result.pieces,
        turn_id: result.turn_id,
        schedule_run: result.schedule_run,
        reset: result.reset,
    })?)
}

/// The agent's todos: the plan it set itself, unless its harness reported a
/// newer list, else the harness's.
fn read_agent_todos(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgentTodos = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(todos(control, args.id)?)?)
}

fn todos(control: &mut Control, id: String) -> Result<AgentTodos> {
    let args = ReadAgentTodos { id };
    let (_, agent) = control.resolve_recent(&args.id)?;
    let identity = control
        .agents
        .get(&args.id)
        .context("Agent identity unavailable")?
        .clone();
    let harness = vendetta_agents::agents::interactive::read_todos(&agent, &identity.start);
    control.still(&args.id)?;
    let (conversation, process) = plan_keys(&identity);
    let (supported, todos) =
        vendetta_agents::agents::plans::shown(&conversation, &process, harness)?;
    Ok(AgentTodos {
        id: args.id,
        supported,
        todos,
    })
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
        .launcher()?
        .and_then(|_| control.calling_agent())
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
    let harness = vendetta_agents::agents::interactive::read_todos(&agent, &identity.start)
        .ok()
        .map(|(_, todos)| todos);
    let (_, process) = plan_keys(&identity);
    let todos = args.todos.filter(|todos| !todos.is_empty());
    vendetta_agents::agents::plans::set(&conversation, &process, todos.clone(), harness, |key| {
        vendetta_protocol::process_identity(key)
            .is_some_and(|(_, _, pid, start)| discovery::process_start(pid) == start)
    });
    Ok(serde_json::to_value(PlanSet {
        conversation_key: conversation,
        todos,
    })?)
}

/// The calling agent's todos as clients show them.
fn agent_plan(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: AgentPlan = serde_json::from_value(arguments)?;
    let (id, conversation) = calling_handle(control)?;
    let shown = todos(control, id)?;
    Ok(serde_json::to_value(Plan {
        conversation_key: conversation,
        supported: shown.supported,
        todos: shown.todos,
    })?)
}
