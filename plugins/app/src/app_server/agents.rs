//! Agent requests from the app, each a worker call: create with attachments,
//! stop, interrupt, delete, rename, mute, pin, keep, teams, and a chat's agent.
use super::*;
use vendetta_protocol::rpc::launch::LoginPick;

/// The agent tool behind an app action: projects to start in, history of live
/// and exited conversations, starting a new agent, resuming an exited one, and
/// the projects' colours. History handles are the app's own ([`Connections::resume`]).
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

/// The conversation behind a chat, as a call to a worker names it; none when
/// the chat has none. Every call about a chat gets its key here.
pub(super) fn chat_conversation(shared: &Shared, topic: &str) -> Result<Option<String>> {
    let saved = cached_bindings(shared);
    let bound = saved.topics.get(topic);
    match bound.and_then(|binding| binding["conversation_key"].as_str()) {
        Some(key) => target(shared, key).map(Some),
        None => Ok(None),
    }
}

/// Whether a chat's key names no computer, though it has to.
pub(super) fn unnamed_chat(shared: &Shared, topic: &str) -> bool {
    let saved = cached_bindings(shared);
    let key = saved.topics.get(topic);
    key.and_then(|binding| binding["conversation_key"].as_str())
        .is_some_and(|key| target(shared, key).is_err())
}

/// A saved `key` as a call's target. In the coordinator's app one that names
/// no computer is none: the worker the call reaches would take it for its own
/// copy of the conversation.
pub(super) fn target(shared: &Shared, key: &str) -> Result<String> {
    if shared.coordinator && vendetta_protocol::worker_identity(key).is_none() {
        let state = shared.hub.lock();
        let away = state.workers.iter();
        let away: Vec<&str> = away
            .filter(|worker| worker.state != wire::WorkerState::Linked)
            .map(|worker| worker.name.as_str())
            .collect();
        let sentence = crate::router::names::unnamed_sentence(&away);
        bail!("worker_unreachable: Nothing was done. {sentence}.");
    }
    Ok(key.to_owned())
}

/// The conversation behind a chat to `stop` or `interrupt`. Either is the
/// owner's way out, never refused for an operation the chat's router still
/// holds: the worker's own guards decide, and an uncertain interrupt the
/// router holds settles once the turn or the process ends.
pub(super) fn stop_args(shared: &Shared, args: &Value, action: &str) -> Result<String> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    chat_conversation(shared, topic)?.with_context(|| format!("That chat has no agent to {action}"))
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
    let conversation = chat_or_key(shared, args, "name")?;
    Ok(json!({"conversation_key": conversation, "name": name}))
}

/// The worker's `mute_agents` for the conversation behind a chat.
pub(super) fn mute_args(shared: &Shared, args: &Value) -> Result<MuteAgents> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let muted = args["muted"].as_bool().context("Missing muted")?;
    let conversation =
        chat_conversation(shared, topic)?.context("That chat has no agent to mute")?;
    Ok(MuteAgents {
        agents: vec![conversation],
        muted,
    })
}

/// Mutes or unmutes the agent behind a chat. The router hears of it from the
/// worker, and every device gets the chat's `topic` event from there.
pub(super) fn mute(shared: &Shared, arguments: MuteAgents) -> Result<Value> {
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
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
    let Some(topic) = topic else {
        return Ok(None);
    };
    let Some(conversation) = chat_conversation(shared, topic)? else {
        return Ok(None);
    };
    // A connection of its own for this read: the worker answers a connection's
    // calls in turn, so it must never hold up the shared one (`MAX_TOOL_READS`
    // bounds how many there are).
    let own = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let reply = own.request_timeout(
        &vendetta_protocol::rpc::conversation::ReadAgentTool {
            conversation_key: conversation,
            key: key.to_owned(),
        },
        Duration::from_secs(8),
    )?;
    Ok(reply.detail)
}

/// What the chat's agent runs in the background, and `job` of it in full, read
/// where it runs at this moment. Nothing for a chat with no agent here.
pub(super) fn agent_jobs(
    shared: &Shared,
    topic: Option<&str>,
    job: Option<String>,
) -> Result<wire::AgentJobs> {
    use vendetta_protocol::rpc::conversation::{ReadAgentJobs, without_it};
    let conversation = match topic {
        Some(topic) => chat_conversation(shared, topic)?,
        None => None,
    };
    let Some(conversation_key) = conversation else {
        return Ok(wire::AgentJobs::default());
    };
    // A connection of its own, as a tool call's read has.
    let own = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let asked = ReadAgentJobs {
        conversation_key,
        job,
    };
    own.request_timeout(&asked, Duration::from_secs(8))
        .or_else(
            |error| match without_it("read_agent_jobs", &format!("{error:#}")) {
                Some(none) => Ok(serde_json::from_value(none)?),
                None => Err(error),
            },
        )
}

/// The worker's `set_pin` for the agent behind a chat.
pub(super) fn pin_args(
    shared: &Shared,
    args: &Value,
) -> Result<vendetta_protocol::rpc::teams::SetPin> {
    let topic = args["topic"].as_str().context("Missing chat")?;
    let pinned = args["pinned"].as_bool().context("Missing pinned")?;
    let conversation =
        chat_conversation(shared, topic)?.context("That chat has no agent to pin")?;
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
        // One whose computer isn't known keeps its place, as one unbound does.
        if let Ok(Some(conversation)) = chat_conversation(shared, topic)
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
    let reply = client(shared)?.request_timeout(&arguments, CALL_TIMEOUT)?;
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
/// A refusal changed nothing and comes back as the error. On a connection of
/// its own, since waiting for the exit takes a while. `shows_waiting`: the app shows a deletion
/// that waits; one that does not would take any success as deleted.
pub(super) fn delete_agent(
    shared: &Shared,
    conversation: &str,
    shows_waiting: bool,
) -> Result<Value> {
    // Another person's agent: only they delete it.
    ensure!(
        !shared_by_another(conversation),
        "sharer_only: Only the person who shares this project can delete its agents. Nothing was deleted."
    );
    let reply = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?.call_timeout(
        "delete_agent",
        json!({"agent": conversation}),
        run_time(),
    )?;
    if reply["rejected"] == true {
        let reason = reply["reason"].as_str().unwrap_or("It was refused");
        bail!("{reason}. Nothing was deleted.");
    }
    // Its computer is off: nothing is deleted yet, and the chat says so itself.
    if reply["deletion"].is_object() {
        if !shows_waiting {
            bail!("{}.", reply["reason"].as_str().unwrap_or("It waits"));
        }
        return Ok(json!({"conversation_key": reply["agent"], "waits": true,
            "computer": reply["deletion"]["computer"]}));
    }
    ensure!(reply["deleted"] == true, "Invalid deletion receipt");
    let mut deleted = json!({"conversation_key": reply["agent"]});
    // Why what it was doing goes on without it.
    if reply["continues"].is_string() {
        deleted["continues"] = reply["continues"].clone();
    }
    Ok(deleted)
}

/// The owner takes back a deletion that waits, or puts away one that was refused.
pub(super) fn take_back_deletion(shared: &Shared, conversation: &str) -> Result<Value> {
    let asked = json!({"agent": conversation});
    let answer = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?
        .call("take_back_deletion", asked)?;
    if answer["taken_back"] != true {
        bail!("{}.", answer["reason"].as_str().unwrap_or("It was refused"));
    }
    Ok(json!({"conversation_key": conversation}))
}

/// Arguments for the worker's `move_agent` from `agents move`.
pub(super) fn move_args(shared: &Shared, args: &Value) -> Result<Value> {
    let conversation = chat_or_key(shared, args, "move")?;
    let mut asked = json!({"agent": conversation});
    for field in ["to", "knowing", "project", "stop"] {
        if let Some(value) = args[field].as_str() {
            asked[field] = json!(value);
        }
    }
    if args["only_moving"] == true {
        asked["only_moving"] = json!(true);
    }
    Ok(asked)
}

/// Moves a chat to another of the owner's computers, or checks how a move stands.
pub(super) fn move_agent(shared: &Shared, asked: Value) -> Result<Value> {
    if let Some(conversation) = asked["agent"].as_str() {
        ensure!(
            !shared_by_another(conversation),
            "sharer_only: Only the person who shares this project can move its agents."
        );
    }
    vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?.call_timeout(
        "move_agent",
        asked,
        run_time(),
    )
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
    // A manager's first message is its request.
    let words = if args["manager"] == true {
        "task"
    } else {
        "prompt"
    };
    let text = args[words]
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
        Some(topic) => chat_conversation(shared, topic)?
            .with_context(|| format!("That chat has no conversation to {what}")),
        None => target(
            shared,
            args["conversation_key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .context("Missing chat")?,
        ),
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
    topics
        .iter()
        .map(|topic| {
            let topic = topic.as_str().context("Invalid chat")?;
            chat_conversation(shared, topic)?.context("A chosen chat has no agent conversation")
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
    // A form's, by what most computers start with.
    if !arguments["model"].is_null() || !arguments["effort"].is_null() {
        arguments["fit"] = json!(true);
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
    let conversation =
        chat_conversation(shared, topic)?.context("That chat has no manager to set")?;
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
    let conversation =
        chat_conversation(shared, topic)?.context("That chat has no conversation")?;
    Ok(json!({ "conversation_key": conversation }))
}

/// Drops the shared control connection after a lost reply, so the next
/// request opens a fresh one.
/// A send's uploaded videos and documents together.
pub(super) const MAX_SEND_UPLOAD_BYTES: u64 = 1024 * 1024 * 1024;

/// Stops the live agent behind a chat with the core's guarded shutdown, the
/// one `/stop` and the chooser use: exact identity, no open question or
/// approval, one SIGTERM, and confirmed exit. All calls share one control
/// connection, since agent handles belong to it. Nothing is typed into the
/// agent's terminal or added to the chat, and nothing is retried; the router
/// sees the exit as any other and marks the chat exited.
pub(super) fn stop_agent(shared: &Shared, conversation: &str) -> Result<(Value, String)> {
    // Another person's agent: only they stop it, and nothing is sent.
    ensure!(
        !shared_by_another(conversation),
        "sharer_only: Only the person who shares this project can stop its agents. Nothing was stopped."
    );
    let client = client(shared)?;
    let (id, process) = chat_agent(&client, conversation, "Nothing was stopped.")?;
    // Record restorable metadata before the process exits, so a later prompt
    // in the chat resumes the conversation.
    look(&client, "list_history", "Nothing was stopped.")?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The stop's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout(
            "close_agent",
            json!({"id": id, "guard_state": true}),
            run_time(),
        )
        .map_err(|error| unsent(&error, "Nothing was stopped.").unwrap_or_else(uncertain))?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    let mut stopped = json!({});
    // Why what it was doing goes on without it.
    if receipt["continues"].is_string() {
        stopped["continues"] = receipt["continues"].clone();
    }
    if receipt["terminated"] == true {
        return Ok((stopped, process));
    }
    // It got the SIGTERM and runs on: the chat shows it stopping, then Force stop.
    if receipt["stopping"] == true {
        stopped["stopping"] = true.into();
        return Ok((stopped, process));
    }
    if receipt["rejected"] != true {
        return Err(uncertain());
    }
    bail!(
        "Nothing was stopped: the agent has a question or approval open, or it changed. Answer it or interrupt the agent first."
    )
}

/// Force stop: the core's `kill_agent`, SIGKILL to the exact process a Stop
/// did not end; a question or approval open does not hold it back. The core
/// refuses any other process, a new run of the chat's conversation included.
pub(super) fn force_stop_agent(shared: &Shared, conversation: &str) -> Result<(Value, String)> {
    const UNDONE: &str = "Nothing was force stopped.";
    ensure!(
        !shared_by_another(conversation),
        "sharer_only: Only the person who shares this project can stop its agents. {UNDONE}"
    );
    let client = client(shared)?;
    let (id, process) = live_agent(&client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The force stop's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout("kill_agent", json!({"id": id}), run_time())
        .map_err(|error| unsent(&error, UNDONE).unwrap_or_else(uncertain))?;
    if receipt["id"] != id {
        return Err(uncertain());
    }
    if receipt["killed"] == true {
        return Ok((json!({}), process));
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

/// What a restart changes of how the agent runs; what is absent stays.
#[derive(Clone, Copy, Default)]
pub(super) struct RestartChange {
    /// Without a terminal, or in one.
    pub(super) headless: Option<bool>,
    /// The login it goes on with.
    pub(super) login: Option<LoginPick>,
}

/// Restart: the core's `restart_agent`, the owner's. The exact process stops
/// and its conversation resumes in the same chat on the harness build a
/// launch starts now, as it ran but for `change`; messages it held are sent
/// again once. Refused mid-turn or with a question or approval open, unless `force`.
pub(super) fn restart_agent(
    shared: &Shared,
    conversation: &str,
    force: bool,
    change: RestartChange,
) -> Result<Value> {
    const UNDONE: &str = "Nothing was restarted.";
    ensure!(
        !shared_by_another(conversation),
        "sharer_only: Only the person who shares this project can restart its agents. {UNDONE}"
    );
    let client = client(shared)?;
    let (id, _) = live_agent(&client, conversation, UNDONE)?;
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The restart's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let mut params = json!({"id": id, "force": force});
    if let Some(headless) = change.headless {
        params["headless"] = json!(headless);
    }
    if let Some(login) = change.login {
        params["login"] = json!(login);
    }
    let receipt = client
        .call_timeout("restart_agent", params, run_time())
        .map_err(|error| {
            restart_error(shared, conversation, &error, UNDONE).unwrap_or_else(uncertain)
        })?;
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

/// An error the worker answered on `restart_agent`: an older worker refusing
/// `headless` or `login` gets `runs_older`, and any other answered refusal keeps its words
/// with `undone`. None when the restart may have run ([`vendetta_protocol_rt::may_have_run`]).
fn restart_error(
    shared: &Shared,
    conversation: &str,
    error: &anyhow::Error,
    undone: &str,
) -> Option<anyhow::Error> {
    if vendetta_protocol_rt::may_have_run(error) {
        return None;
    }
    let said = error.to_string();
    if said.contains("unknown field `headless`") || said.contains("unknown field `login`") {
        let worker = vendetta_protocol::worker_identity(conversation)
            .map(|(id, _)| format!("computer {id}"))
            .or_else(|| {
                shared
                    .hub
                    .lock()
                    .serving_worker()
                    .map(|name| format!("computer {name}"))
            })
            .unwrap_or_else(|| "computer it runs on".to_owned());
        return Some(anyhow::anyhow!(vendetta_protocol::rpc::launch::runs_older(
            &worker
        )));
    }
    if said.ends_with(undone) || said.ends_with("nothing was restarted.") {
        Some(anyhow::anyhow!("{said}"))
    } else if said.ends_with('.') {
        Some(anyhow::anyhow!("{said} {undone}"))
    } else {
        Some(anyhow::anyhow!("{said}. {undone}"))
    }
}

/// One read-only worker call: its error ends with `undone`, such as "Nothing was stopped.".
pub(super) fn look(
    client: &vendetta_protocol_rt::Client,
    method: &str,
    undone: &str,
) -> Result<Value> {
    client
        .call_timeout(method, json!({}), CALL_TIMEOUT)
        .map_err(|error| anyhow::anyhow!("{error}. {undone}"))
}

/// Whether `conversation` is one another person shares.
fn shared_by_another(conversation: &str) -> bool {
    let own = vendetta_protocol::on_its_worker(conversation);
    vendetta_protocol::peer_identity(own).is_some()
}

/// Refuses what changes the agent of a chat whose worker is out of reach: the
/// listings lack that agent, which runs on all the same.
fn worker_in_reach(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<()> {
    use vendetta_protocol::rpc::coordinator::{ListWorkersReply, WorkerState};
    let Some((id, _)) = vendetta_protocol::worker_identity(conversation) else {
        return Ok(());
    };
    let listed = look(client, "list_workers", undone)?;
    let away = serde_json::from_value::<ListWorkersReply>(listed)?
        .workers
        .into_iter()
        .find(|worker| worker.id == id && worker.state != WorkerState::Linked);
    if let Some(worker) = away {
        bail!(
            "worker_unreachable: {} can't be reached. {undone}",
            worker.name
        );
    }
    Ok(())
}

/// The refusal of a call that never left for the agent's worker, as its link
/// ended just before; none when the call may have run.
fn unsent(error: &anyhow::Error, undone: &str) -> Option<anyhow::Error> {
    let said = error.to_string();
    (!vendetta_protocol_rt::uncertain(error) && said.starts_with("worker_unreachable: "))
        .then(|| anyhow::anyhow!("{said}. {undone}"))
}

/// The exact live agent behind a chat's conversation, with no question or
/// approval open: its handle and process key. Each refusal ends with `undone`.
pub(super) fn chat_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<(String, String)> {
    let (id, agent) = listed_agent(client, conversation, undone)?;
    ensure!(
        agent["state"] != "approval",
        "An approval is waiting; answer it or interrupt the agent first. {undone}"
    );
    no_question(&agent, undone)?;
    Ok((id, process_of(&agent)))
}

fn no_question(agent: &Value, undone: &str) -> Result<()> {
    ensure!(
        agent["question_pending"] != true,
        "A question is waiting; answer or cancel it first. {undone}"
    );
    Ok(())
}

fn process_of(agent: &Value) -> String {
    agent["process_key"].as_str().unwrap_or_default().to_owned()
}

/// The exact live agent behind a chat's conversation, whatever it waits on.
fn live_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<(String, String)> {
    listed_agent(client, conversation, undone).map(|(id, agent)| (id, process_of(&agent)))
}

/// The one listed agent of `conversation`, with its handle.
pub(super) fn listed_agent(
    client: &vendetta_protocol_rt::Client,
    conversation: &str,
    undone: &str,
) -> Result<(String, Value)> {
    worker_in_reach(client, conversation, undone)?;
    let listed = look(client, "list_agents", undone)?;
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
/// Ctrl+C in the terminal for others. The owner's ends one that waits on an
/// approval too. The agent keeps running; nothing is
/// added to the chat (its caller marks the newest message), and nothing is retried.
pub(super) fn interrupt_turn(shared: &Shared, conversation: &str) -> Result<Value> {
    const UNDONE: &str = "Nothing was interrupted.";
    let client = vendetta_protocol_rt::Client::connect(&shared.control, "messaging")?;
    let (id, agent) = listed_agent(&client, conversation, UNDONE)?;
    no_question(&agent, UNDONE)?;
    let mut params = json!({"id": id});
    if agent["state"] == "approval" {
        ensure!(
            !shared_by_another(conversation),
            "sharer_only: Only the person who shares this project can end a turn that waits on an approval. {UNDONE}"
        );
        params["approval"] = true.into();
    }
    let uncertain = || {
        anyhow::Error::new(vendetta_protocol_rt::Uncertain(
            "The interrupt's outcome is unknown; check the agent before trying again.".into(),
        ))
    };
    let receipt = client
        .call_timeout("interrupt_agent", params, CALL_TIMEOUT)
        .map_err(|error| unsent(&error, UNDONE).unwrap_or_else(uncertain))?;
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
