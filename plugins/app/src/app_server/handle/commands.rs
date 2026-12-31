//! Action, schedule, task, and page request dispatch and worker RPC calls.
use super::super::*;
use super::{Lane, Recorded, spawn_request_as};
use vendetta_protocol::rpc::schedules::ScheduleRuns;

/// Identifies an action, schedule, or task request across dispatch and background execution.
pub(super) struct ActionCall<'a> {
    pub(super) connection: u64,
    pub(super) recorded: Option<Recorded>,
    pub(super) kind: &'a str,
    pub(super) request: String,
    pub(super) action: String,
}

/// Whether a `schedule`, `task`, or `agents` request changes something, so
/// the same one again after a dropped link must answer its first result
/// rather than run twice. Reads run again.
pub(super) fn changes(kind: &str, action: &str, args: &Value) -> bool {
    match kind {
        "schedule" => !matches!(action, "list" | "history" | "preview"),
        "agents" => {
            !(matches!(
                action,
                "projects"
                    | "options"
                    | "history"
                    | "conversation"
                    | "project_colors"
                    | "project_files"
                    | "info"
                    | "commands"
                    | "team_choices"
                    | "team_updates"
            ) || (action == "move" && args["to"].as_str().is_none()))
        }
        _ => true,
    }
}

/// Behind which of the `device`'s changes this one waits, so that the last of
/// two is the one that stays. None behind one that takes long and concerns one
/// agent alone, which only what else is done to that chat waits for.
pub(super) fn lane(device: &str, kind: &str, action: &str, args: &Value) -> Option<Lane> {
    match (kind, action) {
        // Each is an agent's of its own, and a stop waits for nothing.
        ("agents", "create" | "resume" | "stop" | "force_stop" | "interrupt") => None,
        // Status poll (`move` without `to`) is a read and has no lane.
        ("agents", "move") if args["to"].as_str().is_none() => None,
        // With what the owner last wrote in it.
        ("schedule", "run") => Some(Lane::behind(device)),
        ("agents", "restart" | "delete" | "take_back_deletion" | "move" | "set_choice") => {
            let chat = args["topic"].as_str().or(args["conversation_key"].as_str());
            Some(Lane::of(format!("{device} {}", chat.unwrap_or_default())))
        }
        _ => Some(Lane::of(device)),
    }
}

/// One `schedule`, `task`, or `agents` request; `recorded`, its device and
/// ID when it changes something, gets the result of one that runs on.
pub(super) fn command_request(
    shared: &Arc<Shared>,
    device: &str,
    call: ActionCall<'_>,
    args: &Value,
) -> Result<Option<Value>> {
    let ActionCall {
        connection,
        recorded,
        kind,
        request,
        action,
    } = call;
    if kind == "agents"
        && let Some(act) = groups::action(shared, &action, args)?
    {
        spawn_request_as(shared, connection, recorded, kind, request, action, act)?;
        return Ok(None);
    }
    if kind == "agents" && action == "restart" {
        let conversation = stop_args(shared, args, "restart")?;
        let force = args["force"] == true;
        let change = RestartChange {
            headless: args["headless"].as_bool(),
            login: args
                .get("login")
                .filter(|login| !login.is_null())
                .map(|login| serde_json::from_value(login.clone()))
                .transpose()
                .map_err(|_| anyhow::anyhow!("login must be {{provider, source?}}"))?,
        };
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| restart_agent(worker, &conversation, force, change),
        )?;
        return Ok(None);
    }
    if kind == "agents" && matches!(action.as_str(), "stop" | "force_stop" | "interrupt") {
        let conversation = stop_args(shared, args, &action.replace('_', " "))?;
        let topic = args["topic"].as_str().map(str::to_owned);
        let action_name = action.clone();
        // At once: the agent itself may be out of reach.
        if action_name != "interrupt"
            && let Some(topic) = &topic
        {
            shared.hub.stop_waiting(connection, topic);
        }
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| {
                if action_name != "interrupt" {
                    let (done, process) = if action_name == "stop" {
                        stop_agent(worker, &conversation)?
                    } else {
                        force_stop_agent(worker, &conversation)?
                    };
                    // Its agent exited, unless the Stop only reached it.
                    if done["stopping"] != true
                        && let Some(topic) = &topic
                    {
                        worker.hub.lock().mark_stopped(topic, &process);
                        worker.hub.changed.notify_all();
                    }
                    Ok(done)
                } else {
                    let done = interrupt_turn(worker, &conversation)?;
                    // The chat keeps where its turn was cut short, for every device and reload.
                    let mut state = worker.hub.lock();
                    if state.mark_interrupted(&topic) {
                        drop(state);
                        worker.hub.changed.notify_all();
                    }
                    Ok(done)
                }
            },
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "conversation" {
        let hash = args["hash"].as_str().context("Missing conversation")?;
        ensure!(crate::app::is_hash(hash), "Invalid conversation");
        let hash = hash.to_owned();
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| Ok(json!(linked_chat(worker, &hash)?)),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "mute" {
        let arguments = mute_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| mute(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "pin" {
        let arguments = pin_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| pin(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "reorder" {
        let arguments = reorder_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| reorder(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "ephemeral" {
        let arguments = ephemeral_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| ephemeral(worker, arguments),
        )?;
        return Ok(None);
    }
    // A new agent's chat opens at once; a terminal window's agent
    // has none and is the worker's reply alone.
    if kind == "agents" && action == "create" && args["placement"] != "terminal" {
        let owner = shared.clone();
        let device = device.to_owned();
        let args = args.clone();
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |_| starting::create(&owner, &device, &args),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "retry" {
        let retried = starting::retry(shared, args)?;
        return Ok(Some(agents_answer(request, &action, json!(retried))));
    }
    if kind == "agents"
        && action == "delete"
        && let Some(topic) = args["topic"].as_str()
        && starting::starting_chat(shared, topic)
    {
        let deleted = starting::delete_starting(shared, topic)?;
        return Ok(Some(agents_answer(request, &action, json!(deleted))));
    }
    if kind == "agents" && action == "delete" {
        let conversation = match chat_or_key(shared, args, "delete") {
            Ok(conversation) => conversation,
            Err(error) => {
                // One that is over has no computer to ask: the router deletes it.
                let topic = args["topic"].as_str();
                let topic = topic.filter(|topic| unnamed_chat(shared, topic));
                if let Some(topic) = topic
                    && shared.hub.delete_over(connection, topic)?
                {
                    return Ok(Some(agents_answer(
                        request,
                        &action,
                        json!({"topic": topic}),
                    )));
                }
                return Err(error);
            }
        };
        let shows_waiting = args["waits"] == true;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| delete_agent(worker, &conversation, shows_waiting),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "take_back_deletion" {
        let conversation = chat_or_key(shared, args, "take back the deletion of")?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| take_back_deletion(worker, &conversation),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "move" {
        let arguments = move_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| move_agent(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents" && action == "keep" {
        let arguments = keep_args(shared, args)?;
        spawn_request_as(
            shared,
            connection,
            recorded,
            kind,
            request,
            action,
            move |worker| keep(worker, arguments),
        )?;
        return Ok(None);
    }
    if kind == "agents"
        && matches!(
            action.as_str(),
            "snooze" | "unsnooze" | "settle" | "unsettle"
        )
    {
        let topic = args["topic"].as_str().context("Missing chat")?;
        let now = crate::app_devices::now_ms();
        {
            let mut state = shared.hub.lock();
            match action.as_str() {
                "snooze" => state.snooze(
                    topic,
                    args["until_ms"].as_i64().context("Missing until_ms")?,
                    now,
                )?,
                "unsnooze" => state.unsnooze(topic, now)?,
                "settle" => state.settle(topic, wire::SettledWhy::Manual, now)?,
                _ => state.unsettle(topic, now)?,
            }
        }
        shared.hub.changed.notify_all();
        return Ok(Some(agents_answer(request, &action, json!({}))));
    }
    if kind == "agents" && action == "avatar" {
        set_avatar(shared, args)?;
        return Ok(Some(agents_answer(request, &action, json!({}))));
    }
    let (method, arguments) = if kind == "schedule" {
        schedule_call(&action, args)?
    } else if kind == "agents" && action == "rename" {
        ("rename_agent", rename_args(shared, args)?)
    } else if kind == "agents" && action == "assign" {
        ("assign_agents", assign_args(shared, args)?)
    } else if kind == "agents" && action == "release" {
        ("release_agents", release_args(shared, args)?)
    } else if kind == "agents" && action == "managers" {
        ("set_managers", managers_args(shared, args)?)
    } else if kind == "agents" && action == "create" {
        ("create_agent", create_args(shared, args)?)
    } else if kind == "agents" && action == "info" {
        ("agent_info", info_args(shared, args)?)
    } else if kind == "agents" && action == "commands" {
        ("agent_commands", info_args(shared, args)?)
    } else if kind == "agents" && action == "set_choice" {
        ("set_agent_choice", set_choice_args(shared, args)?)
    } else if kind == "agents" && action == "team_choices" {
        ("team", team_args(shared, args)?)
    } else if kind == "agents" && action == "set_team_choice" {
        ("set_team_choice", set_team_choice_args(shared, args)?)
    } else if kind == "agents" && action == "team_updates" {
        ("teams", json!({}))
    } else if kind == "agents" && action == "set_team_updates" {
        ("set_team_updates", set_team_updates_args(shared, args)?)
    } else if kind == "agents" {
        agents_call(&action, args)?
    } else {
        ensure!(
            shared.tasks.load(Ordering::Relaxed),
            "No plugin serves tasks"
        );
        ensure!(action == "mutate", "Unsupported task action");
        (
            "service_call",
            tasks_call(vendetta_protocol::tasks::TASK_MUTATE, args.clone()),
        )
    };
    // A read whose last answer the client holds names that answer's etag.
    let etag = args["etag"]
        .as_str()
        .filter(|_| !changes(kind, &action, args))
        .map(str::to_owned);
    let mut arguments = arguments;
    if let Some(fields) = arguments.as_object_mut() {
        fields.remove("etag");
    }
    spawn_call(
        shared,
        ActionCall {
            connection,
            recorded,
            kind,
            request,
            action,
        },
        method,
        arguments,
        etag,
    )?;
    Ok(None)
}

/// A read's answer for a client that keeps the last one and named its `held`
/// etag (empty for none): `{etag, value}`, or `{etag, unchanged: true}` when
/// it is that answer again. A history read after each chat's state change
/// then costs ~60 B, not ~30 KB.
pub(in super::super) fn tagged_answer(held: &str, value: Value) -> Value {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(value.to_string().as_bytes());
    let etag: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if etag == held {
        json!({"etag": etag, "unchanged": true})
    } else {
        json!({"etag": etag, "value": value})
    }
}

/// An `agents` request answered at once.
fn agents_answer(request: String, action: &str, value: Value) -> Value {
    wire::tagged(
        "agents_result",
        &wire::ActionResult {
            request,
            action: action.to_owned(),
            ok: true,
            value: Some(value),
            ..Default::default()
        },
    )
}

/// One page action: `pin {topic, blob}` and `unpin {topic, page}` change a
/// chat's pins, and every device gets its `topic` event; `open {page, topic?}`
/// answers with the page's current blob, title, and chat, and whether it is a copy; `load {blob}` and
/// `save {blob, data}` read and replace the page's saved JSON, `load`
/// answering with the saved value or `null`; `watch {blob}` and `unwatch
/// {page}` follow its changes (`page_state`).
pub(in super::super) fn page_request(
    shared: &Shared,
    connection: u64,
    action: Option<&str>,
    args: &wire::PageArgs,
) -> Result<Option<Value>> {
    let text = |key: &str| {
        match key {
            "topic" => args.topic.as_deref(),
            "blob" => args.blob.as_deref(),
            _ => args.page.as_deref(),
        }
        .with_context(|| format!("Missing {key}"))
    };
    match action {
        Some("pin") => {
            shared.hub.lock().pin_page(text("topic")?, text("blob")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("unpin") => {
            shared
                .hub
                .lock()
                .unpin_page(text("topic")?, text("page")?)?;
            shared.hub.changed.notify_all();
            Ok(None)
        }
        Some("open") => {
            let opened = (shared.hub.lock()).open_page(args.topic.as_deref(), text("page")?, false);
            opened.map(Some)
        }
        Some("load") => {
            let pages = shared.hub.lock().pages.clone();
            let page = crate::app::page_name(text("blob")?).context("That is not a page")?;
            vendetta_protocol_rt::page_state::load(&pages, page).map(Some)
        }
        Some("save") => {
            let pages = shared.hub.lock().pages.clone();
            let data = args.data.as_ref().context("Missing data")?;
            let blob = text("blob")?;
            let page = crate::app::page_name(blob).context("That is not a page")?;
            super::super::page_state::save(shared, connection, page, data, || {
                vendetta_protocol_rt::page_state::save(&pages, page, data)
            })?;
            Ok(None)
        }
        Some("watch") => {
            super::super::page_state::watch(shared, connection, text("blob")?).map(Some)
        }
        Some("unwatch") => {
            super::super::page_state::unwatch(shared, connection, text("page")?);
            Ok(None)
        }
        _ => bail!("Unsupported page action"),
    }
}

/// A send's page marks, checked against the pages as the worker has them.
pub(in super::super) fn page_marks(
    shared: &Shared,
    marks: Option<Vec<wire::PageMark>>,
) -> Result<Option<crate::page_marks::Resolved>> {
    let marks = crate::page_marks::from_send(marks)?;
    if marks.is_empty() {
        return Ok(None);
    }
    let client = client(shared)?;
    crate::page_marks::resolve(&marks, |plugin, page| {
        let value = client.call_timeout(
            "ui_page",
            json!({"plugin": plugin, "page": page}),
            CALL_TIMEOUT,
        )?;
        Ok(serde_json::from_value(value)?)
    })
    .map(Some)
}

/// A chat's slash commands: the agent's, less those this router handles
/// itself, and the router's own that work from the app.
pub(in super::super) fn chat_commands(value: &Value, harnesses: &[wire::Harness]) -> Value {
    let agent = value["commands"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let provider = value["provider"].as_str().unwrap_or_default();
    let capabilities = harnesses
        .iter()
        .find(|harness| harness.id == provider)
        .map_or(&[][..], |harness| harness.capabilities.as_slice());
    json!({
        "live": value["live"].as_bool().unwrap_or(false),
        "commands": crate::router::commands::app_commands(capabilities, agent),
    })
}

/// `schedule_history`'s workers that did not answer, as the sentences apps show
/// for the runs missing here (`missing`).
fn name_missing_runs(answer: &mut Value) -> Result<()> {
    let Some(unanswered) = answer
        .as_object_mut()
        .and_then(|answer| answer.remove("unanswered"))
    else {
        return Ok(());
    };
    let runs: ScheduleRuns = serde_json::from_value(json!({"unanswered": unanswered}))
        .context("Invalid schedule history")?;
    answer["missing"] = json!(runs.missing());
    Ok(())
}

/// Runs one scheduler or hub call off the connection thread and answers that
/// connection alone. A call is sent once: a reply lost after the request went
/// out is reported as uncertain, and the owner decides what happens next.
pub(in super::super) fn spawn_call(
    shared: &Arc<Shared>,
    call: ActionCall<'_>,
    method: &'static str,
    arguments: Value,
    etag: Option<String>,
) -> Result<()> {
    let ActionCall {
        connection,
        recorded,
        kind,
        request,
        action,
    } = call;
    let timeout = if matches!(method, "run_schedule" | "create_agent") {
        run_time()
    } else {
        CALL_TIMEOUT
    };
    spawn_request_as(
        shared,
        connection,
        recorded,
        kind,
        request,
        action,
        move |worker| {
            let mut value = match method {
                "list_history" => worker.connections.list_history(arguments)?,
                "resume_agent" => worker.connections.resume(arguments)?,
                _ => client(worker)?.call_timeout(method, arguments, timeout)?,
            };
            if method == "schedule_history" {
                name_missing_runs(&mut value)?;
                link_chats(
                    worker,
                    &mut value["history"],
                    |run| &run["receipt"]["conversation_key"],
                );
            } else if method == "list_history" {
                value = json!({"entries": history_entries_for(worker, &value["entries"])});
            } else if method == "list_projects" {
                let mut projects = projects(&value);
                {
                    let state = worker.hub.lock();
                    if let Some(own) = state.own_worker() {
                        super::super::projections::name_places(
                            &mut projects,
                            &own.name,
                            &state.worker_names,
                        );
                    }
                }
                worker.hub.lock().set_projects(&projects)?;
                worker.hub.changed.notify_all();
                value = json!(projects);
            } else if method == "launch_options" {
                let mut options = serde_json::from_value::<wire::LaunchOptions>(value)
                    .context("Invalid launch options")?;
                if let Some(own) = worker.hub.lock().own_worker() {
                    if let Some(host) = options.headless.remove("host") {
                        options.headless.insert(own.name.clone(), host);
                    }
                    if let Some(host) = options.defaults.remove("host") {
                        options.defaults.insert(own.name.clone(), host);
                    }
                }
                value = json!(options);
            } else if method == "agent_commands" {
                let harnesses = worker.hub.lock().harnesses.clone();
                value = chat_commands(&value, &harnesses);
            } else if method == "set_agent_choice" {
                // A refusal says why in the owner's words; nothing changed.
                if value["changed"] != true && value["switching"] != true {
                    bail!(
                        "{}",
                        value["message"]
                            .as_str()
                            .unwrap_or("The agent's model and effort could not be changed.")
                    );
                }
                value = json!(
                    serde_json::from_value::<wire::AgentChoiceChange>(value)
                        .context("Invalid model change")?
                );
            } else if method == "team" || method == "set_team_choice" {
                value = json!(
                    serde_json::from_value::<wire::TeamChoices>(
                        json!({"choices": value["choices"]})
                    )
                    .context("Invalid team choices")?
                );
            } else if method == "teams" {
                // `agents team_updates`: the global setting; nothing else reads `teams` here.
                value = json!(wire::TeamUpdates {
                    on: value["team_updates"] == true
                });
            } else if method == "set_team_updates" {
                value = json!(wire::TeamUpdates {
                    on: value["on"] == true
                });
            } else if method == "project_colors" {
                value = json!(project_colors(&value));
            }
            Ok(match etag {
                Some(held) => tagged_answer(&held, value),
                None => value,
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_without_to_is_a_read_with_no_lane() {
        let poll = json!({"topic": "t1"});
        assert!(!changes("agents", "move", &poll));
        assert!(lane("dev", "agents", "move", &poll).is_none());

        let start = json!({"topic": "t1", "to": "mini"});
        assert!(changes("agents", "move", &start));
        assert!(lane("dev", "agents", "move", &start).is_some());
    }
}
