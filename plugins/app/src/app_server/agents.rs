//! Agent requests from the app, each a worker call: create with attachments,
//! stop, interrupt, delete, rename, mute, pin, keep, teams, and a chat's agent.
use super::*;

pub(super) fn client(shared: &Shared) -> Result<Arc<vendetta_protocol_rt::Client>> {
    connection(&shared.client, &shared.control)
}

/// The connection drawn pictures are read on, and nothing else: the worker
/// answers a connection's calls in turn, and rows' pictures never wait behind
/// a history or run that waits on another worker.
pub(super) fn pictures_client(shared: &Shared) -> Result<Arc<vendetta_protocol_rt::Client>> {
    connection(&shared.pictures, &shared.control)
}

/// The connection a send's page marks are read on, and nothing else: a
/// send waits for them on its device's connection, whose fetches wait behind it.
pub(super) fn page_marks_client(shared: &Shared) -> Result<Arc<vendetta_protocol_rt::Client>> {
    connection(&shared.page_marks, &shared.control)
}

/// A connection of its own, for a call the worker may pass on ([`passed_on`]):
/// it answers a connection's calls in turn, and one passed to a sandbox whose
/// link is cut waits for the next link.
pub(super) fn own_client(shared: &Shared) -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::Client::connect(&shared.control, "messaging")
}

/// Whether the worker may pass `method` on to an agent's sandbox: every
/// command it retries there, and what is read or set of one agent.
pub(super) fn passed_on(method: &str) -> bool {
    vendetta_protocol::RETRIED.contains(&method)
        || matches!(
            method,
            "set_agent_choice" | "agent_info" | "agent_commands" | "team"
        )
}

fn connection(
    slot: &Mutex<Option<Arc<vendetta_protocol_rt::Client>>>,
    control: &std::path::Path,
) -> Result<Arc<vendetta_protocol_rt::Client>> {
    let mut client = slot.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(current) = client.as_ref().filter(|client| !client.closed()) {
        return Ok(current.clone());
    }
    let connected = Arc::new(vendetta_protocol_rt::Client::connect(control, "messaging")?);
    *client = Some(connected.clone());
    Ok(connected)
}

/// The agent tool behind an app action: projects to start in, history of live
/// and exited conversations, starting a new agent, resuming an exited one, and
/// the projects' colours.
pub(super) fn agents_call(action: &str, args: &Value) -> Result<(&'static str, Value)> {
    let method = match action {
        "projects" => "list_projects",
        "project_set" => "project_set",
        "options" => "launch_options",
        "history" => "list_history",
        "create" => "create_agent",
        "resume" => "resume_agent",
        "project_colors" => "project_colors",
        "project_files" => "project_files",
        "trust_project" => "trust_project",
        "start_declared" => "start_declared",
        "approve_project_item" => "approve_project_item",
        "canvas_color" => "canvas_color",
        _ => bail!("Unsupported agent action"),
    };
    let mut arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Agent arguments must be an object"),
    };
    if action == "project_set" {
        let id = args["id"].as_str().context("Missing project")?;
        arguments = json!({ "id": id });
        for field in ["name", "default_place"] {
            if let Some(value) = args[field].as_str() {
                arguments[field] = json!(value);
            }
        }
        if let Some(color) = args["color"].as_u64() {
            ensure!(color < 12, "A project colour is 0 to 11");
            arguments["color"] = json!(color);
        }
    }
    if action == "canvas_color" {
        let project = args["project"].as_str().context("Missing canvas project")?;
        let color = args["color"].as_u64().context("Missing canvas color")?;
        arguments = json!({ "project": project, "color": color });
        if let Some(person) = args["person"].as_str() {
            arguments["person"] = json!(person);
        }
    }
    Ok((method, arguments))
}

/// The app router's binding of a chat to its conversation.
pub(super) fn chat_binding(shared: &Shared, topic: &str) -> Option<Value> {
    bindings(shared)
        .remove(topic)
        .filter(|binding| binding["conversation_key"].as_str().is_some())
}

/// The conversation behind a chat to `stop` or `interrupt`. Either is the
/// owner's way out, never refused for an operation the chat's router still
/// holds: the worker's own guards decide, and an uncertain interrupt the
/// router holds settles once the turn or the process ends.
pub(super) fn stop_args(shared: &Shared, args: &Value, action: &str) -> Result<String> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let binding = chat_binding(shared, topic)
        .with_context(|| format!("That chat has no agent to {action}"))?;
    Ok(binding["conversation_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// Sets a chat's picture: `{topic, emoji}`, `{topic, image, mime}` with the
/// image in base64, or `{topic}` alone to remove it.
pub(super) fn set_avatar(shared: &Shared, args: &Value) -> Result<()> {
    use crate::app::{MAX_AVATAR_BYTES, Picture};
    let topic = args["topic"]
        .as_str()
        .context("Only agent chats have a picture")?;
    let picture = match (&args["emoji"], &args["image"]) {
        (Value::Null, Value::Null) => None,
        (Value::String(emoji), Value::Null) => {
            Some(Picture::Emoji(crate::app::avatar_emoji(emoji)?))
        }
        (Value::Null, Value::String(data)) => {
            ensure!(
                data.len() <= MAX_AVATAR_BYTES.div_ceil(3) * 4,
                "A chat picture must be at most 512 KiB"
            );
            let bytes = STANDARD.decode(data).context("Invalid picture encoding")?;
            let mime = args["mime"].as_str().context("Missing picture type")?;
            Some(Picture::Image(crate::app::avatar_image(mime, bytes)?))
        }
        _ => bail!("A chat picture is an emoji or an image"),
    };
    shared.hub.lock().set_avatar(topic, picture)?;
    shared.hub.changed.notify_all();
    Ok(())
}

/// A rename names the conversation behind an app chat, or one `history` lists.
pub(super) fn rename_args(shared: &Shared, args: &Value) -> Result<Value> {
    let name = args["name"].as_str().context("Missing name")?;
    let conversation = match args["topic"].as_str() {
        Some(topic) => chat_binding(shared, topic)
            .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
            .context("That chat has no conversation to name")?,
        None => args["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .context("Missing chat")?
            .to_owned(),
    };
    Ok(json!({"conversation_key": conversation, "name": name}))
}

/// The worker's `mute_agents` for the conversation behind a chat.
pub(super) fn mute_args(shared: &Shared, args: &Value) -> Result<MuteAgents> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let muted = args["muted"].as_bool().context("Missing muted")?;
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("That chat has no agent to mute")?;
    Ok(MuteAgents {
        agents: vec![conversation],
        muted,
    })
}

/// Mutes or unmutes the agent behind a chat. The router hears of it from the
/// worker, and every device gets the chat's `topic` event from there.
pub(super) fn mute(shared: &Shared, arguments: MuteAgents) -> Result<Value> {
    let reply = own_client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid mute receipt")?;
    Ok(json!({"conversation_key": conversation, "muted": reply.muted}))
}

/// One tool call of the chat's conversation in full, read from its transcript
/// at this moment. None when the chat has no agent here, its harness keeps no
/// transcript, or the call is no longer found: the line stays as it is.
pub(super) fn tool_detail(
    shared: &Shared,
    topic: Option<&str>,
    key: &str,
) -> Result<Option<wire::ToolDetail>> {
    let Some(binding) = topic.and_then(|topic| chat_binding(shared, topic)) else {
        return Ok(None);
    };
    let conversation = binding["conversation_key"]
        .as_str()
        .context("That chat has no conversation")?;
    // A connection of its own for this read: the worker answers a connection's
    // calls in turn, so it must never hold up the shared one (`MAX_TOOL_READS`
    // bounds how many there are).
    let own = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let reply = own.request_timeout(
        &vendetta_protocol::rpc::conversation::ReadAgentTool {
            conversation_key: conversation.to_owned(),
            key: key.to_owned(),
        },
        Duration::from_secs(8),
    )?;
    Ok(reply.detail)
}

/// The worker's `set_pin` for the agent behind a chat.
pub(super) fn pin_args(
    shared: &Shared,
    args: &Value,
) -> Result<vendetta_protocol::rpc::teams::SetPin> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let pinned = args["pinned"].as_bool().context("Missing pinned")?;
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("That chat has no agent to pin")?;
    Ok(vendetta_protocol::rpc::teams::SetPin {
        agent: Some(conversation),
        pinned,
        ..Default::default()
    })
}

/// Pins or unpins an agent or a project for the owner, and answers with the
/// pins as the apps see them: every device gets the `pinned` event.
pub(super) fn pin(
    shared: &Shared,
    arguments: vendetta_protocol::rpc::teams::SetPin,
) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    Ok(pinned(shared, reply))
}

/// The worker's pins taken by the hub, and as the apps see them.
pub(super) fn pinned(shared: &Shared, pins: vendetta_protocol::rpc::teams::Pins) -> Value {
    let pinned = {
        let mut state = shared.hub.lock();
        state.set_owner_pins(pins);
        state.topic_pins()
    };
    shared.hub.changed.notify_all();
    json!({"agents": pinned.agents, "projects": pinned.projects})
}

/// The worker's `set_agent_order` for sibling chats named by topic ID.
pub(super) fn reorder_args(
    shared: &Shared,
    args: &Value,
) -> Result<vendetta_protocol::rpc::teams::SetAgentOrder> {
    let topics = args["topics"]
        .as_array()
        .context("Missing topics")?
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>();
    anyhow::ensure!(!topics.is_empty(), "Name at least one chat to reorder");
    let mut agents = Vec::with_capacity(topics.len());
    for topic in topics {
        if let Some(conversation) = chat_binding(shared, topic)
            .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
            && !agents.contains(&conversation)
        {
            agents.push(conversation);
        }
    }
    anyhow::ensure!(!agents.is_empty(), "No bound agents to reorder");
    Ok(vendetta_protocol::rpc::teams::SetAgentOrder { agents })
}

/// Updates the shared manual agent order on the worker or coordinator; every
/// device's `list` event, when the list moved, precedes the reply.
pub(super) fn reorder(
    shared: &Shared,
    arguments: vendetta_protocol::rpc::teams::SetAgentOrder,
) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    // The list it moves is emitted here, before the reply goes.
    shared.hub.lock().set_order(reply.order);
    shared.hub.changed.notify_all();
    Ok(json!({}))
}

/// The worker's `keep_agents` for the conversation behind a chat, or one
/// `history` lists.
pub(super) fn keep_args(shared: &Shared, args: &Value) -> Result<KeepAgents> {
    let kept = args["kept"].as_bool().context("Missing kept")?;
    let conversation = chat_or_key(shared, args, "keep")?;
    Ok(KeepAgents {
        agents: vec![conversation],
        kept,
    })
}

/// Keeps a conversation from auto-delete, or no longer. The router hears of
/// it from the worker, and every device gets the chat's `topic` event from
/// there.
pub(super) fn keep(shared: &Shared, arguments: KeepAgents) -> Result<Value> {
    let reply = own_client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid keep receipt")?;
    Ok(json!({"conversation_key": conversation, "kept": reply.kept}))
}

/// The owner's Delete, confirmed in the app where it was offered: the
/// worker's `delete_agent` stops the agent, if live and idle, and deletes its
/// conversation with every chat and topic, as `/delete` does; its files stay.
/// A refusal changed nothing and comes back as the error.
pub(super) fn delete_agent(shared: &Shared, conversation: &str) -> Result<Value> {
    // Another person's agent: only they delete it.
    ensure!(
        vendetta_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can delete its agents. Nothing was deleted."
    );
    let reply = own_client(shared)?.call_timeout(
        "delete_agent",
        json!({"agent": conversation}),
        RUN_TIMEOUT,
    )?;
    if reply["rejected"] == true {
        let reason = reply["reason"].as_str().unwrap_or("It was refused");
        bail!("{reason}. Nothing was deleted.");
    }
    ensure!(reply["deleted"] == true, "Invalid deletion receipt");
    Ok(json!({"conversation_key": reply["agent"]}))
}

/// A new agent's first message, checked: its caption, its photos (also in
/// the worker's arguments), documents, or a voice note to transcribe.
pub(super) struct FirstMessage {
    pub(super) text: Option<String>,
    pub(super) attachments: Vec<Attachment>,
}

/// `create` with attachments: everything checked here, before anything
/// starts, with `send`'s limits. Photos go to the worker with the first
/// message; documents and a voice note are handled by the start
/// (`starting.rs`).
pub(super) fn create_with_attachments(
    shared: &Shared,
    device: &str,
    args: &Value,
) -> Result<(Value, FirstMessage)> {
    ensure!(
        args["placement"] != "terminal",
        "A first message needs the project's Agents tab, not a terminal window"
    );
    let listed: Vec<wire::SendAttachment> = match &args["attachments"] {
        Value::Null => Vec::new(),
        listed => serde_json::from_value(listed.clone()).context("Invalid attachments")?,
    };
    let attachments = attachments(shared, device, &listed)?;
    ensure!(
        attachments
            .iter()
            .all(|attachment| attachment.marks.is_empty()),
        "A new agent's first message has no marks"
    );
    ensure!(attachments.len() <= 10, "At most ten attachments");
    let text = args["prompt"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let voice = attachments
        .iter()
        .any(|attachment| attachment.kind == AttachmentKind::Voice);
    ensure!(
        !voice || (attachments.len() == 1 && text.is_none()),
        "A voice note must be sent on its own"
    );
    ensure!(
        args["manager"] != true || voice,
        "A manager's first message is its request: text or one voice note"
    );
    ensure!(
        attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Document)
            .map(|attachment| attachment.bytes.len())
            .sum::<usize>()
            <= 40 * 1024 * 1024,
        "Documents exceed the combined 40 MiB limit"
    );
    let images: Vec<Value> = attachments
        .iter()
        .filter(|attachment| attachment.kind == AttachmentKind::Photo)
        .map(|attachment| {
            json!({"mime_type": attachment.mime, "data": STANDARD.encode(&attachment.bytes)})
        })
        .collect();
    let mut arguments = create_args(shared, args)?;
    if let Some(fields) = arguments.as_object_mut() {
        fields.remove("attachments");
        if !images.is_empty() {
            fields.insert("images".into(), json!(images));
        }
    }
    Ok((arguments, FirstMessage { text, attachments }))
}

/// An owner's attachments, checked and measured as `send` takes them; a
/// video, or a document that names an upload, is the device's complete
/// upload, staged to keep.
pub(super) fn attachments(
    shared: &Shared,
    device: &str,
    list: &[wire::SendAttachment],
) -> Result<Vec<Attachment>> {
    let mut attachments = Vec::new();
    let mut uploaded_bytes = 0u64;
    for attachment in list {
        let kind = match attachment.kind.as_deref() {
            Some("photo") => AttachmentKind::Photo,
            Some("voice") => AttachmentKind::Voice,
            Some("document") => AttachmentKind::Document,
            Some("video") => AttachmentKind::Video,
            _ => bail!("Unsupported attachment"),
        };
        if let Some(upload) = attachment.upload.as_deref() {
            ensure!(
                matches!(kind, AttachmentKind::Video | AttachmentKind::Document),
                "Only videos and documents are uploaded"
            );
            let checked = shared.uploads().checked(device, upload)?;
            ensure!(
                checked.video == (kind == AttachmentKind::Video),
                "That upload is not a {}",
                if checked.video { "document" } else { "video" }
            );
            uploaded_bytes += checked.meta.size;
            ensure!(
                uploaded_bytes <= MAX_SEND_UPLOAD_BYTES,
                "Uploads exceed the combined 1 GiB limit"
            );
            let directory = shared.hub.media().directory().to_path_buf();
            let staged = crate::media_store::Store::stage_upload(
                &directory,
                &checked.path,
                &checked.sha,
                &checked.meta,
            )?;
            attachments.push(Attachment {
                kind,
                mime: checked.meta.mime.clone(),
                bytes: Vec::new(),
                file_name: checked.meta.name.clone(),
                duration: None,
                marks: Vec::new(),
                video: Some(staged),
            });
            continue;
        }
        let mime = attachment
            .mime
            .as_deref()
            .unwrap_or("application/octet-stream")
            .to_owned();
        let bytes = STANDARD
            .decode(attachment.data.as_deref().unwrap_or_default())
            .context("Invalid attachment encoding")?;
        crate::app::validate_upload(kind, &mime, &bytes)?;
        // A recording's length is what the server measures, never what the
        // device declares: here, before the chat's lock.
        let duration = match kind {
            AttachmentKind::Voice => Some(crate::app::measure_voice(&bytes, &shared.stop)?),
            _ => attachment
                .duration
                .as_ref()
                .and_then(serde_json::Number::as_u64)
                .map(|d| d as u32),
        };
        attachments.push(Attachment {
            kind,
            mime,
            bytes,
            file_name: attachment
                .file_name
                .as_deref()
                .filter(|name| name.len() <= 255 && !name.contains(['/', '\0']))
                .map(str::to_owned),
            duration,
            marks: match &attachment.marks {
                None => Vec::new(),
                Some(marks) => {
                    ensure!(
                        marks.len() <= crate::marks::MAX_MARKS,
                        "Invalid picture marks"
                    );
                    marks.clone()
                }
            },
            video: None,
        });
    }
    Ok(attachments)
}

/// The conversation behind a chat, or the one `history` lists by its key.
pub(super) fn chat_or_key(shared: &Shared, args: &Value, what: &str) -> Result<String> {
    match args["topic"].as_str() {
        Some(topic) => chat_binding(shared, topic)
            .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
            .with_context(|| format!("That chat has no conversation to {what}")),
        None => Ok(args["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .context("Missing chat")?
            .to_owned()),
    }
}

/// The worker's `ephemeral_agents` for the conversation behind a chat, or
/// one `history` lists.
pub(super) fn ephemeral_args(shared: &Shared, args: &Value) -> Result<EphemeralAgents> {
    let ephemeral = args["ephemeral"].as_bool().context("Missing ephemeral")?;
    Ok(EphemeralAgents {
        agents: vec![chat_or_key(shared, args, "make ephemeral")?],
        ephemeral,
    })
}

/// Makes a conversation ephemeral, or no longer; every device gets the
/// chat's `topic` event once the router hears of it from the worker.
pub(super) fn ephemeral(shared: &Shared, arguments: EphemeralAgents) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
    let conversation = reply
        .agents
        .into_iter()
        .next()
        .context("Invalid ephemeral receipt")?;
    Ok(json!({"conversation_key": conversation, "ephemeral": reply.ephemeral}))
}

/// The conversations behind app chats, in order, for the team actions.
pub(super) fn chat_conversations(
    shared: &Shared,
    topics: &Value,
    what: &str,
) -> Result<Vec<String>> {
    let topics = topics
        .as_array()
        .with_context(|| format!("Missing {what}"))?;
    ensure!(topics.len() <= 64, "At most 64 chats at once");
    let bindings = bindings(shared);
    topics
        .iter()
        .map(|topic| {
            let topic = topic.as_str().context("Invalid chat")?;
            bindings
                .get(topic)
                .and_then(|binding| binding["conversation_key"].as_str())
                .map(str::to_owned)
                .context("A chosen chat has no agent conversation")
        })
        .collect()
}

/// A new agent, or a new manager with the chats it is to manage; `in_team`,
/// a manager's chat, puts either in that manager's team from its start.
pub(super) fn create_args(shared: &Shared, args: &Value) -> Result<Value> {
    let mut arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => bail!("Agent arguments must be an object"),
    };
    if let Some(members) = arguments
        .as_object_mut()
        .and_then(|args| args.remove("members"))
    {
        arguments["members"] = json!(chat_conversations(shared, &members, "chats")?);
    }
    if let Some(team) = arguments
        .as_object_mut()
        .and_then(|args| args.remove("in_team"))
        .filter(|team| !team.is_null())
    {
        let manager = chat_conversations(shared, &json!([team]), "manager")?;
        arguments["managed_by"] = json!(manager[0]);
    }
    // A project group: a received shared project starts the agent at its
    // sharer's, which checks the share's role.
    if let Some(group) = arguments
        .as_object_mut()
        .and_then(|args| args.remove("group"))
    {
        let group = group.as_str().context("Invalid project group")?;
        let project = shared
            .hub
            .lock()
            .group(group)
            .map(str::to_owned)
            .context("That project is no longer listed")?;
        match crate::split_shared_project(&project) {
            Some((name, person)) => {
                arguments["person"] = json!(person);
                arguments["project"] = json!(name);
            }
            None => arguments["project"] = json!(project),
        }
    }
    Ok(arguments)
}

/// The chats to put under the manager behind a chat.
pub(super) fn assign_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["manager"]]), "manager")?;
    let members = chat_conversations(shared, &args["members"], "chats")?;
    Ok(json!({"manager": manager[0], "members": members}))
}

/// The chats to take out of one manager's team, or out of every team, or
/// whose teams to dissolve.
pub(super) fn release_args(shared: &Shared, args: &Value) -> Result<Value> {
    let mut call = json!({"agents": chat_conversations(shared, &args["topics"], "chats")?});
    if !args["manager"].is_null() {
        call["manager"] =
            json!(chat_conversations(shared, &json!([args["manager"]]), "manager")?[0]);
    }
    Ok(call)
}

/// A chat's managers, set to exactly these chats.
pub(super) fn managers_args(shared: &Shared, args: &Value) -> Result<Value> {
    let agent = chat_conversations(shared, &json!([args["topic"]]), "chat")?;
    let managers = chat_conversations(shared, &args["managers"], "managers")?;
    Ok(json!({"agent": agent[0], "managers": managers}))
}

/// The manager behind a chat, for its team's model and effort.
pub(super) fn team_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["topic"]]), "manager")?;
    Ok(json!({"manager": manager[0]}))
}

/// What the agents of the manager behind a chat run with, for one provider.
pub(super) fn set_team_choice_args(shared: &Shared, args: &Value) -> Result<Value> {
    let manager = chat_conversations(shared, &json!([args["topic"]]), "manager")?;
    let provider = args["provider"].as_str().context("Missing provider")?;
    let choice: wire::LaunchChoice = serde_json::from_value(json!({
        "model": args["model"], "effort": args["effort"],
    }))
    .context("Invalid model or effort")?;
    Ok(json!({"manager": manager[0], "provider": provider,
        "model": choice.model, "effort": choice.effort}))
}

/// The worker's `set_team_updates`: the manager behind `topic`'s own
/// setting, or with no `topic` the global one.
pub(super) fn set_team_updates_args(shared: &Shared, args: &Value) -> Result<Value> {
    let on = args["on"].as_bool().context("Missing on")?;
    let Some(topic) = args["topic"].as_str() else {
        return Ok(json!({"on": on}));
    };
    let conversation = chat_binding(shared, topic)
        .and_then(|binding| binding["conversation_key"].as_str().map(str::to_owned))
        .context("That chat has no manager to set")?;
    Ok(json!({"agent": conversation, "on": on}))
}

/// The running agent behind a chat, moved to another model, effort, or both.
pub(super) fn set_choice_args(shared: &Shared, args: &Value) -> Result<Value> {
    let mut call = info_args(shared, args)?;
    let choice: wire::LaunchChoice = serde_json::from_value(json!({
        "model": args["model"], "effort": args["effort"],
    }))
    .context("Invalid model or effort")?;
    call["model"] = json!(choice.model);
    call["effort"] = json!(choice.effort);
    Ok(call)
}

/// The conversation behind a chat, for `agent_info` and `agent_commands`.
pub(super) fn info_args(shared: &Shared, args: &Value) -> Result<Value> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let conversation = bindings(shared)
        .get(topic)
        .and_then(|binding| binding["conversation_key"].as_str())
        .map(str::to_owned)
        .context("That chat has no conversation")?;
    Ok(json!({ "conversation_key": conversation }))
}

/// A send's uploaded videos and documents together.
pub(super) const MAX_SEND_UPLOAD_BYTES: u64 = 1024 * 1024 * 1024;

/// Drops the shared control connection after a lost reply, so the next
/// request opens a fresh one.
pub(super) fn forget_client(shared: &Shared) {
    *shared.client.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Stops the live agent behind a chat with the core's guarded shutdown, the
/// one `/stop` and the chooser use: exact identity, no open question or
/// approval, one SIGTERM, and confirmed exit. All its calls go on one
/// connection, since agent handles belong to it. Nothing is typed into the
/// agent's terminal or added to the chat, and nothing is retried; the router
/// sees the exit as any other and marks the chat exited.
pub(super) fn stop_agent(shared: &Shared, conversation: &str) -> Result<Value> {
    // Another person's agent: only they stop it, and nothing is sent.
    ensure!(
        vendetta_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can stop its agents. Nothing was stopped."
    );
    let client = own_client(shared)?;
    let id = chat_agent(&client, conversation, "Nothing was stopped.")?;
    // Record restorable metadata before the process exits, so a later prompt
    // in the chat resumes the conversation.
    look(&client, "list_history", json!({}), "Nothing was stopped.")?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The stop's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout(
            "close_agent",
            json!({"id": id, "guard_state": true}),
            CALL_TIMEOUT,
        )
        .map_err(|_| uncertain())?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    let mut stopped = json!({});
    // Why what it was doing goes on without it.
    if receipt["continues"].is_string() {
        stopped["continues"] = receipt["continues"].clone();
    }
    if receipt["terminated"] == true {
        return Ok(stopped);
    }
    // It got the SIGTERM and runs on: the chat shows it stopping, then Force stop.
    if receipt["stopping"] == true {
        stopped["stopping"] = true.into();
        return Ok(stopped);
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    bail!(
        "Nothing was stopped: the agent has a question or approval open, or it changed. Resolve it in the agent's terminal first."
    )
}

/// Force stop: the core's `kill_agent`, SIGKILL to the exact process a Stop
/// did not end; a question or approval open does not hold it back. The core
/// refuses any other process, a new run of the chat's conversation included.
pub(super) fn force_stop_agent(shared: &Shared, conversation: &str) -> Result<Value> {
    const UNDONE: &str = "Nothing was force stopped.";
    ensure!(
        vendetta_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can stop its agents. {UNDONE}"
    );
    let client = own_client(shared)?;
    let id = live_agent(&client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The force stop's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout("kill_agent", json!({"id": id}), CALL_TIMEOUT)
        .map_err(|_| uncertain())?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    if receipt["killed"] == true {
        return Ok(json!({}));
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    let reason = receipt["reason"].as_str().unwrap_or_default();
    bail!(
        "{}",
        reason
            .strip_prefix("not_stopping: ")
            .unwrap_or(if reason.is_empty() { UNDONE } else { reason })
    )
}

/// Restart: the core's `restart_agent`, the owner's. The exact process stops
/// and its conversation resumes in the same chat on the harness build a
/// launch starts now; messages it held are sent again once. Refused mid-turn
/// or with a question or approval open, unless `force`.
pub(super) fn restart_agent(shared: &Shared, conversation: &str, force: bool) -> Result<Value> {
    const UNDONE: &str = "Nothing was restarted.";
    ensure!(
        vendetta_protocol::peer_identity(conversation).is_none(),
        "sharer_only: Only the person who shares this project can restart its agents. {UNDONE}"
    );
    let client = own_client(shared)?;
    let id = live_agent(&client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The restart's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout(
            "restart_agent",
            json!({"id": id, "force": force}),
            RESTART_TIMEOUT,
        )
        .map_err(|_| uncertain())?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    if receipt["restarted"] == true {
        let mut restarted = json!({"resending": receipt["resending"]});
        if receipt["continues"].is_string() {
            restarted["continues"] = receipt["continues"].clone();
        }
        return Ok(restarted);
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    let reason = receipt["reason"].as_str().unwrap_or_default();
    // `busy:` asks the device to offer Force restart.
    bail!("{}", if reason.is_empty() { UNDONE } else { reason })
}

/// A restart waits for the stop, a force stop after it, and the resume.
const RESTART_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Resumes the conversation of a history entry the app was last listed. The
/// entry's handle is the shared connection's own, so the conversation is
/// listed again on the resume's; one no longer listed is left to the handle.
pub(super) fn resume(shared: &Shared, mut arguments: Value) -> Result<Value> {
    let listed = arguments["id"].as_str().and_then(|id| {
        let history = shared.history.lock().unwrap_or_else(|p| p.into_inner());
        history.get(id).cloned()
    });
    if let Some(conversation) = listed {
        let client = own_client(shared)?;
        let history = look(
            &client,
            "list_history",
            json!({"conversation_key": conversation}),
            "Nothing was resumed.",
        )?;
        let id = history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["conversation_key"] == *conversation)
            .map(|entry| entry["id"].clone());
        if let Some(id) = id {
            arguments["id"] = id;
            return client.call_timeout("resume_agent", arguments, CALL_TIMEOUT);
        }
    }
    client(shared)?.call_timeout("resume_agent", arguments, CALL_TIMEOUT)
}

/// The most history handles [`note_history`] keeps, two of the longest
/// listings and more; past it only the newest listing's.
const MAX_LISTED: usize = 5000;

/// The conversations of a history just listed, by handle, for [`resume`]: a
/// search's few leave those an earlier listing gave another device.
pub(super) fn note_history(shared: &Shared, entries: &Value) {
    let listed: Vec<(String, String)> = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let conversation = entry["conversation_key"].as_str()?;
            Some((entry["id"].as_str()?.to_owned(), conversation.to_owned()))
        })
        .collect();
    let mut history = shared.history.lock().unwrap_or_else(|p| p.into_inner());
    if history.len() + listed.len() > MAX_LISTED {
        history.clear();
    }
    history.extend(listed);
}

/// One read-only worker call before a change, whose error is therefore
/// certain and ends with `undone`, such as "Nothing was stopped.".
fn look(
    client: &vendetta_protocol_rt::Client,
    method: &str,
    params: Value,
    undone: &str,
) -> Result<Value> {
    client
        .call_timeout(method, params, CALL_TIMEOUT)
        .map_err(|error| anyhow::anyhow!("{error}. {undone}"))
}

/// The exact live agent behind a chat's conversation, with no question or
/// approval open. Each refusal ends with `undone`.
fn chat_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<String> {
    let (id, agent) = listed_agent(client, conversation, undone)?;
    ensure!(
        agent["state"] != "approval",
        "An approval is waiting in the agent's terminal; resolve it there first. {undone}"
    );
    ensure!(
        agent["question_pending"] != true,
        "A question is waiting; answer or cancel it first. {undone}"
    );
    Ok(id)
}

/// The exact live agent behind a chat's conversation, whatever it waits on.
fn live_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<String> {
    listed_agent(client, conversation, undone).map(|(id, _)| id)
}

/// The one listed agent of `conversation`, with its handle.
fn listed_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<(String, Value)> {
    let listed = look(client, "list_agents", json!({}), undone)?;
    let agents = listed["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let matching = |field: &str, value: &Value| {
        agents
            .iter()
            .filter(|agent| !value.is_null() && agent[field] == *value)
            .count()
    };
    let agent = match agents
        .iter()
        .filter(|agent| agent["conversation_key"] == conversation)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => bail!("This chat's agent is not running. {undone}"),
        [agent] => *agent,
        _ => bail!("Several agents run this conversation. {undone}"),
    };
    let id = agent["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .with_context(|| format!("The agent's identity is unavailable. {undone}"))?;
    ensure!(
        matching("id", &agent["id"]) == 1 && matching("process_key", &agent["process_key"]) == 1,
        "The agent's identity is ambiguous. {undone}"
    );
    Ok((id.to_owned(), agent.clone()))
}

/// Ends the running turn of the live agent behind a chat through the core's
/// `interrupt_agent`, as Escape does: natively for Claude, omp, and OpenCode,
/// Ctrl+C in the terminal for others. The agent keeps running; nothing is
/// added to the chat (its caller marks the newest message), and nothing is retried.
pub(super) fn interrupt_turn(shared: &Shared, conversation: &str) -> Result<Value> {
    const UNDONE: &str = "Nothing was interrupted.";
    let client = own_client(shared)?;
    let id = chat_agent(&client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The interrupt's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout("interrupt_agent", json!({"id": id}), CALL_TIMEOUT)
        .map_err(|_| uncertain())?;
    if receipt["id"] != id.as_str() {
        return Err(uncertain());
    }
    if receipt["interrupt_sent"] == true {
        return Ok(json!({}));
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    let why =
        serde_json::from_value::<vendetta_protocol::InputBlockReason>(receipt["reason"].clone())
            .unwrap_or(vendetta_protocol::InputBlockReason::Unavailable);
    bail!("{} {UNDONE}", why.stop_message())
}
